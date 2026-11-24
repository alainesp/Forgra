use super::*;

fn drive_core_tab_key(
    app: &mut TuiApp,
    view: MainView,
    key: KeyEvent,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
) {
    let (log_tx, _) = mpsc::unbounded_channel();
    if app.active_core_view() != Some(view) {
        app.open_core_tab(view);
    }
    app.focus_pane = FocusPane::Main;
    app.handle_key(key, app_tx, &log_tx).unwrap();
}

#[test]
fn keyed_run_events_update_independent_active_tasks() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
            transcript_events: Vec::new(),
            transcript_had_omissions: false,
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
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
            transcript_events: Vec::new(),
            transcript_had_omissions: false,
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
fn waiting_task_finish_resets_activity_and_dashboard_shows_idle() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_key, _) = seed_active_task_tab(&mut app, "waiting");
    let task_id = write_task_with_status(
        &root,
        "waiting",
        TaskStatus::WaitingForUser,
        StepStatus::WaitingForUser,
        OffsetDateTime::now_utc(),
    );
    let task_dir = task_root(&root, task_id);

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Ok(crate::task_runner::TaskOutcome {
            task_id,
            status: TaskStatus::WaitingForUser,
            task_dir,
        }),
    }));

    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .last_activity_at
            .is_some()
    );
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .last_activity_at = Some(OffsetDateTime::now_utc() - time::Duration::seconds(61));
    let cards = app.dashboard_cards();
    let debug = format!("{cards:?}");
    assert!(
        cards
            .iter()
            .any(|card| card.selection == TaskCardSelection::Active(task_key))
    );
    assert!(debug.contains("idle "), "{debug}");
}

#[test]
fn recent_waiting_run_without_active_activity_hides_idle() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.recent_tasks = vec![dashboard_recent_task(
        &root,
        "waiting recent",
        TaskStatus::WaitingForUser,
    )];

    let cards = app.dashboard_cards();
    let debug = format!("{cards:?}");

    assert!(
        cards
            .iter()
            .any(|card| matches!(card.selection, TaskCardSelection::Recent(_)))
    );
    assert!(!debug.contains("idle "), "{debug}");
}

#[test]
fn step_start_keeps_detached_run_hidden_by_default() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
fn step_start_does_not_auto_open_detached_run() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let (task_key, task_id) = seed_detached_active_task(&mut app, &root, "test");

    send_step_started(&mut app, task_key, task_id);

    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert_eq!(active_task_tab_count(&app, task_key), 0);
}

#[test]
fn step_start_keeps_existing_tab_visible_without_focusing_it() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
fn refresh_active_tasks_does_not_refresh_project_state() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
fn refresh_tasks_does_not_recover_orphaned_running_metadata() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "orphan");

    app.refresh_tasks();

    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert_eq!(metadata.status, TaskStatus::Running);
    assert_eq!(metadata.steps[0].status, StepStatus::Running);
}

#[test]
fn refresh_tasks_reuses_unchanged_cached_metadata_and_reparses_changed_metadata() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let changed_id = write_task_with_status(
        &root,
        "changed",
        TaskStatus::Completed,
        StepStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
    );
    let unchanged_id = write_task_with_status(
        &root,
        "unchanged",
        TaskStatus::Completed,
        StepStatus::Completed,
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    app.refresh_tasks();

    let unchanged_path = task_metadata_path(&task_root(&root, unchanged_id));
    app.recent_task_cache
        .entries
        .get_mut(&unchanged_path)
        .unwrap()
        .task
        .metadata
        .title = "cached unchanged".to_owned();
    let changed_path = task_metadata_path(&task_root(&root, changed_id));
    let mut changed_metadata: TaskMetadata = read_json(&changed_path).unwrap();
    changed_metadata.title = "changed metadata title with new length".to_owned();
    changed_metadata.updated_at = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(10);
    write_json(&changed_path, &changed_metadata).unwrap();

    app.refresh_tasks();

    assert_eq!(
        app.recent_task(changed_id).unwrap().metadata.title,
        "changed metadata title with new length"
    );
    assert_eq!(
        app.recent_task(unchanged_id).unwrap().metadata.title,
        "cached unchanged"
    );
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
fn passive_startup_does_not_recover_live_running_tasks() {
    let AppFixture {
        workspace,
        app: owner,
    } = AppFixture::new();
    let root = workspace.root.clone();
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
fn stale_tui_owner_file_writes_synthetic_crash_report_on_acquire() {
    let (_temp, root) = temp_root();
    let owner_path = forgra_root(&root).join("tui-owner.json");
    fs::create_dir_all(owner_path.parent().unwrap()).unwrap();
    write_json(
        &owner_path,
        &TuiOwnerInfo {
            pid: 4242,
            executable: Some("old-forgra.exe".to_owned()),
            cwd: "old-cwd".to_owned(),
            started_at: OffsetDateTime::UNIX_EPOCH,
        },
    )
    .unwrap();

    let mut attempt = TuiOwnerLock::acquire(&root, &root);
    assert!(attempt.warning.is_none());
    let owner = attempt.owner.take().expect("workspace owner");
    let crashes = fs::read_dir(forgra_root(&root).join("crashes"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();

    assert_eq!(crashes.len(), 1);
    let report = fs::read_to_string(&crashes[0]).unwrap();
    assert!(report.contains("| Kind | tui_owner_lost |"), "{report}");
    assert!(report.contains("previous_pid=4242"), "{report}");
    assert!(
        report.contains("previous_executable=old-forgra.exe"),
        "{report}"
    );
    assert!(report.contains("previous_cwd=old-cwd"), "{report}");
    drop(owner);
}

#[test]
fn clean_tui_owner_drop_does_not_write_synthetic_crash_report() {
    let (_temp, root) = temp_root();
    let first = TuiOwnerLock::acquire(&root, &root)
        .owner
        .expect("first owner");
    drop(first);

    let second = TuiOwnerLock::acquire(&root, &root)
        .owner
        .expect("second owner");
    let crashes = forgra_root(&root).join("crashes");

    assert!(
        !crashes.exists() || fs::read_dir(&crashes).unwrap().next().is_none(),
        "clean owner replacement should not create a synthetic crash report"
    );
    drop(second);
}

#[test]
fn passive_startup_does_not_restore_or_start_queued_tasks() {
    let AppFixture {
        workspace,
        app: owner,
    } = AppFixture::new();
    let root = workspace.root.clone();
    assert!(owner.owns_workspace());
    let run = queued_recent_task(&root, "ask", OffsetDateTime::UNIX_EPOCH);
    let manifest = super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::scheduler::write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();
    let (app_tx, _) = test_channels();

    let mut passive = test_app(root.clone());
    passive.restore_queued_tasks(&app_tx);
    passive.try_start_queued_tasks(&app_tx);

    assert!(!passive.owns_workspace());
    assert!(passive.active_tasks.is_empty());
    let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(super::scheduler::tui_launch_manifest_path(&run.task_dir).exists());
    assert!(
        passive
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI"))
    );
}

#[test]
fn passive_actions_do_not_refresh_model_catalog_or_mutate_queue() {
    let AppFixture {
        workspace,
        app: owner,
    } = AppFixture::new();
    let root = workspace.root.clone();
    assert!(owner.owns_workspace());
    let item_id = enqueue_git_command(&root, vec!["status".to_owned()], false).unwrap();
    let (app_tx, _) = test_channels();
    let mut passive = test_app(root.clone());

    passive.start_model_catalog_refresh(&app_tx);
    assert!(!passive.model_catalog_pending);
    passive.refresh_queue_lightweight();
    passive.selected_queue_item = passive
        .queue_items
        .iter()
        .position(|item| item.id == item_id)
        .unwrap();
    passive.cancel_selected_queue_item();

    let item = QueueStore::new(root).read_item(item_id).unwrap();
    assert_eq!(item.status, QueueItemStatus::Pending);
    assert!(
        passive
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI"))
    );
}

#[test]
fn passive_composer_git_and_backlog_slashes_do_not_mutate_storage() {
    let AppFixture {
        workspace,
        app: owner,
    } = AppFixture::git();
    let root = workspace.root.clone();
    assert!(owner.owns_workspace());
    let (app_tx, log_tx) = test_channels();
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());

    passive.composer.prompt = "/git status".to_owned();
    passive
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(
        QueueStore::new(root.clone())
            .list_items()
            .unwrap()
            .is_empty()
    );
    assert_eq!(passive.composer.prompt, "/git status");
    assert_passive_error(&passive);

    passive.error_message = None;
    passive.composer.mode = ComposerMode::Workflow;
    passive.composer.workflow_id = "ask".to_owned();
    passive.composer.prompt = "/backlog add from passive".to_owned();
    passive
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(load_backlog_items(&root).unwrap().is_empty());
    assert_eq!(task_metadata_count(&root), 0);
    assert_eq!(passive.composer.prompt, "/backlog add from passive");
    assert_passive_error(&passive);
}

#[test]
fn passive_hidden_composer_slashes_do_not_prepare_tasks() {
    let AppFixture {
        workspace,
        app: owner,
    } = AppFixture::git();
    let root = workspace.root.clone();
    assert!(owner.owns_workspace());
    let (app_tx, log_tx) = test_channels();

    for prompt in [
        "/suggest-features git panel polish",
        "/audit-codebase queue apply",
        "/for-each --from-prompt 'List modules' --do 'Review {{item}}'",
    ] {
        let mut passive = test_app(root.clone());
        assert!(!passive.owns_workspace());
        passive.composer.mode = ComposerMode::Workflow;
        passive.composer.workflow_id = "ask".to_owned();
        passive.composer.prompt = prompt.to_owned();

        passive
            .handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &app_tx,
                &log_tx,
            )
            .unwrap();

        assert_eq!(task_metadata_count(&root), 0, "{prompt}");
        assert!(passive.active_tasks.is_empty(), "{prompt}");
        assert_eq!(passive.composer.prompt, prompt, "{prompt}");
        assert_passive_error(&passive);
    }
}

#[test]
fn async_project_refresh_discards_stale_results_and_gates_pending_worker() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
    assert!(app.service_project_refresh_stale_warning(started_at + Duration::from_secs(11)));
    assert!(
        app.project_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("still running"))
    );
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
fn targeted_backlog_refresh_invalidates_pending_async_snapshot() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    app.project_refresh_pending = Some(ProjectRefreshPending {
        request_id: 11,
        started_at: Instant::now(),
        warned_stale: false,
        invalidated: false,
    });
    let fresh_item = add_backlog_item(
        &root,
        "fresh backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();

    app.refresh_backlog();

    assert!(
        app.project_refresh_pending
            .as_ref()
            .is_some_and(|pending| pending.invalidated)
    );
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![fresh_item.id]
    );

    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::Project {
        request_id: 11,
        result: Box::new(Ok(ProjectRefreshSnapshot {
            explorer_rows: Ok(Vec::new()),
            git_status: Ok(GitStatusSnapshot::default()),
            git_history: Ok(GitHistorySnapshot::default()),
            backlog_items: Ok(Vec::new()),
            skill_names: Ok(Vec::new()),
            worktrees: Ok(WorktreeSnapshot::default()),
            forgra_config: None,
            workflow_target_settings: None,
        })),
    }));

    assert!(app.project_refresh_pending.is_none());
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![fresh_item.id]
    );
}

#[test]
fn refresh_tasks_quarantines_corrupt_metadata_and_keeps_valid_tasks() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let valid_id = write_task_with_status(
        &root,
        "valid task",
        TaskStatus::Completed,
        StepStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
    );
    let corrupt_id = uuid::Uuid::new_v4();
    let corrupt_task_dir = task_root(&root, corrupt_id);
    fs::create_dir_all(&corrupt_task_dir).unwrap();
    let corrupt_metadata_path = task_metadata_path(&corrupt_task_dir);
    fs::write(&corrupt_metadata_path, "{").unwrap();

    app.refresh_tasks();

    assert!(app.recent_task(valid_id).is_some());
    assert!(app.recent_task(corrupt_id).is_none());
    assert!(!corrupt_metadata_path.exists());
    assert!(
        fs::read_dir(corrupt_task_dir.join(".corrupt"))
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("task.json.") && name.ends_with(".corrupt")))
    );
}

#[test]
fn refresh_tasks_preserves_aborted_blocked_task_metadata() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
fn startup_recovery_converts_start_manifest_to_resume_and_preserves_run_options() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(&root, task_id, "orphan");
    let input = WorkflowInput {
        user_prompt: "keep original launch settings".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    let options = TaskOptions::with_runtime_overrides(
        [(
            "step".to_owned(),
            StepHarnessOverride {
                harness: Some(HarnessKind::Claude),
                model: Some("sonnet-preserved".to_owned()),
                effort: Some("high".to_owned()),
                codex_sandbox: Some(CodexSandboxMode::WorkspaceWrite),
                approval_policy: Some(ApprovalPolicy::Auto),
                skill: Some(StepSkillOverride::Skill("reviewer".to_owned())),
            },
        )],
        [(
            "checks".to_owned(),
            vec![vec!["cargo".to_owned(), "check".to_owned()]],
        )],
        BTreeMap::new(),
    )
    .with_step_automation_overrides([("step".to_owned(), StepAutomationMode::Manual)])
    .with_bypass_steps(["review".to_owned()])
    .with_automation(TaskAutomationMode::Automatic)
    .with_serial(true);
    let manifest =
        super::scheduler::TuiLaunchManifest::start_workflow("orphan".to_owned(), input, 1, options);
    let original_manifest = serde_json::to_value(&manifest).unwrap();
    let task_dir = task_root(&root, task_id);
    super::scheduler::write_tui_launch_manifest(&task_dir, &manifest).unwrap();

    let _app = test_app(root.clone());

    let recovered_manifest: serde_json::Value =
        read_json(super::scheduler::tui_launch_manifest_path(&task_dir)).unwrap();
    assert_eq!(recovered_manifest["operation"], "resume");
    assert_eq!(recovered_manifest["options"], original_manifest["options"]);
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
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: Some(OffsetDateTime::UNIX_EPOCH),
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let manifest = super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::scheduler::write_tui_launch_manifest(store.root(), &manifest).unwrap();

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
    assert!(super::scheduler::tui_launch_manifest_path(store.root()).exists());
    assert!(app.active_tasks.is_empty());

    let detail = selected_step_artifact_text_for(
        &RecentTask {
            metadata: recovered,
            task_dir: store.root().to_path_buf(),
        },
        0,
    );
    assert!(
        detail.contains("interrupted before startup recovery"),
        "{detail}"
    );
    assert!(detail.contains("retained worktree:"), "{detail}");
    assert!(detail.contains(worktree.as_str()), "{detail}");
    assert!(
        detail.contains(&format!("lease owner: {task_id}")),
        "{detail}"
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
fn apply_confirmation_enqueues_task_delivery_item() {
    let (_temp, root) = temp_root();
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
fn apply_confirmation_enqueues_fresh_item_after_reworked_apply() {
    let (_temp, root) = temp_root();
    let run = persist_dashboard_recent_task(
        &root,
        dashboard_recent_task(&root, "reworked apply", TaskStatus::Completed),
    );
    write_dashboard_final_patch(&run);
    let task_id = run.metadata.id;
    enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    let store = QueueStore::new(root.clone());
    let items = store.list_items().unwrap();
    let previous_sync_id = items
        .iter()
        .find(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
        .expect("seeded remote sync item")
        .id;
    let reworked_id = items
        .iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
        })
        .expect("seeded task apply item")
        .id;
    let mut previous_sync = store.read_item(previous_sync_id).unwrap();
    previous_sync.status = QueueItemStatus::Succeeded;
    previous_sync.phase = QueuePhase::Completed;
    store.write_item(&previous_sync).unwrap();
    let mut reworked = store.read_item(reworked_id).unwrap();
    reworked.status = QueueItemStatus::Reworked;
    reworked.phase = QueuePhase::Completed;
    store.write_item(&reworked).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let should_quit = app
        .execute_confirmed(ConfirmAction::ApplyFinal { task_id }, &app_tx, &log_tx)
        .unwrap();

    assert!(!should_quit);
    let items = &app.queue_items;
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
            .count(),
        2
    );
    assert!(
        items
            .iter()
            .any(|item| item.id == previous_sync_id && item.status == QueueItemStatus::Succeeded)
    );
    let apply_items = items
        .iter()
        .filter(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
        })
        .collect::<Vec<_>>();
    assert_eq!(apply_items.len(), 2);
    assert!(
        apply_items
            .iter()
            .any(|item| { item.id == reworked_id && item.status == QueueItemStatus::Reworked })
    );
    let fresh = apply_items
        .iter()
        .find(|item| item.id != reworked_id)
        .expect("fresh task apply item");
    assert_eq!(fresh.status, QueueItemStatus::Pending);
    assert_eq!(fresh.phase, QueuePhase::Queued);
    assert_eq!(
        app.status_message,
        Some(format!("queued apply item {}", fresh.id))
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
        let ChannelAppFixture {
            workspace,
            mut app,
            app_tx,
            log_tx,
        } = ChannelAppFixture::new();
        let root = workspace.root.clone();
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
fn apply_shortcut_allows_cancelled_and_reworked_apply_items() {
    for status in [QueueItemStatus::Cancelled, QueueItemStatus::Reworked] {
        let ChannelAppFixture {
            workspace,
            mut app,
            app_tx,
            log_tx,
        } = ChannelAppFixture::new();
        let root = workspace.root.clone();
        let run = persist_dashboard_recent_task(
            &root,
            dashboard_recent_task(&root, &format!("retry-{status:?}"), TaskStatus::Completed),
        );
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

        assert!(matches!(
            app.confirmation.as_ref().map(|(_, action)| action),
            Some(ConfirmAction::ApplyFinal { task_id: id }) if *id == task_id
        ));
        let action = app.confirmation.take().unwrap().1;
        let should_quit = app.execute_confirmed(action, &app_tx, &log_tx).unwrap();
        assert!(!should_quit);
        assert_eq!(
            app.queue_items
                .iter()
                .filter(|item| {
                    matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
                })
                .count(),
            2,
            "{status:?}"
        );
    }
}

#[test]
fn dashboard_resume_reopens_hidden_checkpoint_dialogs() {
    for (presentation, title) in [
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "Workflow Checkpoint",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "Plan Checkpoint",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "! Review found blocking issues",
        ),
        (
            UserQuestionPresentation::GitConflictResolution {
                step: "git".to_owned(),
            },
            "Conflict Resolution",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            "Continue?",
            presentation,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains(title));
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.pending_user_question_dialog().is_none());

        render_to_text(&mut app, 100, 30);
        assert!(dashboard_action_hit_exists(
            &app,
            TaskCardSelection::Recent(run.metadata.id),
            DashboardCardAction::Resume
        ));

        app.resume_selected_dashboard_task(&app_tx);
        let text = render_to_text(&mut app, 100, 30);

        assert!(app.confirmation.is_none());
        assert!(app.active_tasks.is_empty());
        assert!(text.contains(title));
    }
}

#[test]
fn dashboard_resume_reopens_blocked_checks_and_review_dialogs() {
    for (kind, expected) in [
        (
            "checks",
            UserQuestionPresentation::Checkpoint {
                step: "checks".to_owned(),
            },
        ),
        (
            "review",
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = match kind {
            "checks" => reworkable_checks_blocked_task(&root),
            "review" => reworkable_review_blocked_task(&root),
            _ => unreachable!(),
        };
        let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
        app.recent_tasks = vec![run.clone()];
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        render_to_text(&mut app, 120, 40);
        assert!(dashboard_action_hit_exists(
            &app,
            TaskCardSelection::Recent(run.metadata.id),
            DashboardCardAction::Resume
        ));

        app.resume_selected_dashboard_task(&app_tx);
        let dialog = app
            .pending_user_question_dialog()
            .expect("blocked checkpoint dialog");

        assert_eq!(dialog.task_id, run.metadata.id);
        assert_eq!(dialog.presentation, expected);
        assert!(app.active_tasks.is_empty());
    }
}

#[test]
fn dashboard_resume_waiting_run_reopens_hidden_user_input_without_launching() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 0,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": task_id,
                "step_id": "confirm",
                "question": "Approve?",
                "options": [
                    {"label": "Proceed", "description": "Continue."}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());

    app.resume_selected_dashboard_task(&app_tx);
    let text = render_to_text(&mut app, 100, 30);

    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
    assert!(text.contains("Question"));
    assert!(text.contains("Approve?"));
}

#[test]
fn dashboard_resume_persisted_waiting_run_with_draft_reveals_question_without_launching() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Persisted question after restart?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let task_id = run.metadata.id;
    let store = ArtifactStore::open(&root, task_id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    app.composer.prompt = "keep this draft".to_owned();
    app.composer.cursor = app.composer.prompt.len();

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Question waiting"), "{text}");
    assert!(
        !text.contains("Persisted question after restart?"),
        "{text}"
    );
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(task_id),
        DashboardCardAction::Resume
    ));
    let resume = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Resume,
            } if *id == task_id
        )
    });

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            resume.area.x,
            resume.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);

    assert!(app.confirmation.is_none());
    assert!(app.active_tasks.is_empty());
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
    assert!(store.question_path("confirm").exists());
    assert!(text.contains("Question"));
    assert!(text.contains("Persisted question after restart?"));
    assert!(!text.contains("Question waiting"), "{text}");
}

#[tokio::test]
async fn dashboard_resume_stale_waiting_run_with_running_step_queues_resume() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Running,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    app.max_active_tasks = 0;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("queued resume {task_id}").as_str())
    );
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
    assert!(!store.question_path("plan").exists());
    let active = app
        .active_tasks
        .values()
        .find(|active| {
            active.task_id == Some(task_id)
                && active.phase == super::scheduler::ActiveTaskPhase::Queued
        })
        .expect("queued stale waiting resume");
    assert!(active.detached);
    assert_eq!(active.tab_id, None);
}

#[tokio::test]
async fn dashboard_resume_stopped_and_failed_tasks_launches_without_confirmation() {
    for status in [TaskStatus::Stopped, TaskStatus::Failed] {
        let (_temp, root) = temp_root();
        let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
        metadata.status = status;
        let task_id = metadata.id;
        let store = ArtifactStore::create(&root, &metadata).unwrap();
        let (mut app, app_tx, _) = test_app_with_channels(root);
        app.recent_tasks = vec![RecentTask {
            metadata,
            task_dir: store.root().to_path_buf(),
        }];
        app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

        app.resume_selected_dashboard_task(&app_tx);

        assert!(app.confirmation.is_none());
        let active = app
            .active_tasks
            .values()
            .find(|active| active.task_id == Some(task_id))
            .expect("resumed run");
        assert!(active.detached);
        assert_eq!(active.tab_id, None);
        assert!(
            !app.tabs
                .iter()
                .any(|tab| matches!(tab.kind, MainTabKind::ActiveTask(_)))
        );
    }
}

#[tokio::test]
async fn dashboard_resume_stopped_graphless_workflow_rebuilds_start_manifest() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let input = WorkflowInput {
        user_prompt: "Recover graphless resume".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    let mut metadata = TaskMetadata::new("ask", root.clone(), Some(input), TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    metadata.depends_on = vec![dependency];
    metadata.labels = vec!["resume-label".to_owned()];
    metadata.favorite = true;
    metadata.priority = Some("p1".to_owned());
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("queued resume {task_id}").as_str())
    );
    let active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(task_id))
        .expect("resumed graphless run");
    let queued_metadata = read_active_task_metadata(active);
    assert_eq!(queued_metadata.status, TaskStatus::Queued);
    assert_eq!(queued_metadata.depends_on, [dependency]);
    assert_eq!(queued_metadata.labels, ["resume-label"]);
    assert!(queued_metadata.favorite);
    assert_eq!(queued_metadata.priority.as_deref(), Some("p1"));
    assert!(queued_metadata.graph.is_some());
    assert!(!queued_metadata.steps.is_empty());
    assert!(
        queued_metadata
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Pending)
    );

    let manifest_value: serde_json::Value = read_json(super::scheduler::tui_launch_manifest_path(
        active.task_dir.as_ref().unwrap(),
    ))
    .unwrap();
    assert_eq!(manifest_value["operation"], "start");
    assert_eq!(manifest_value["workflow_id"], "ask");
    assert_eq!(
        manifest_value["options"]["depends_on"],
        json!([dependency])
    );
    assert_eq!(
        manifest_value["options"]["labels"],
        json!(["resume-label"])
    );
}

#[tokio::test]
async fn dashboard_resume_dependency_waiting_run_enqueues_without_error() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let dependency = queued_recent_task(&root, "dependency", OffsetDateTime::UNIX_EPOCH);
    let dependency_id = dependency.metadata.id;
    let mut waiting = queued_recent_task(
        &root,
        "waiting",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    waiting.metadata.status = TaskStatus::WaitingForDependencies;
    waiting.metadata.depends_on = vec![dependency_id];
    write_json(task_metadata_path(&waiting.task_dir), &waiting.metadata).unwrap();
    let task_id = waiting.metadata.id;
    app.max_active_tasks = 0;
    app.recent_tasks = vec![waiting, dependency];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("queued resume {task_id}").as_str())
    );
    let active = app
        .active_tasks
        .values()
        .find(|active| {
            active.task_id == Some(task_id)
                && active.phase == super::scheduler::ActiveTaskPhase::Queued
        })
        .expect("queued resume");
    assert!(active.detached);
    assert_eq!(active.tab_id, None);
    let store = ArtifactStore::open(&root, task_id).unwrap();
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForDependencies
    );
}

#[tokio::test(flavor = "current_thread")]
async fn dashboard_resume_historical_pre_execution_blocked_run_ignores_legacy_audit() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 2;
    let running = queued_mutating_recent_task(
        &root,
        "running",
        OffsetDateTime::UNIX_EPOCH,
        "change parser",
        "# Plan\nUpdate src/lib.rs",
    );
    let mut blocked = queued_mutating_recent_task(
        &root,
        "candidate",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        "change same parser",
        "# Plan\nUpdate src/lib.rs",
    );
    blocked.metadata.status = TaskStatus::Blocked;
    write_json(task_metadata_path(&blocked.task_dir), &blocked.metadata).unwrap();
    write_resume_manifest(&blocked);
    blocked.metadata.labels = vec!["bug".to_owned()];
    write_json(task_metadata_path(&blocked.task_dir), &blocked.metadata).unwrap();
    let history_dir = blocked.task_dir.join("history");
    fs::create_dir_all(&history_dir).unwrap();
    let legacy_audit = history_dir.join("dependency-check-0001.json");
    fs::write(&legacy_audit, "{legacy audit").unwrap();
    let task_id = blocked.metadata.id;
    app.recent_tasks = vec![blocked.clone(), running.clone()];
    insert_scheduler_task(
        &mut app,
        &running,
        super::scheduler::ActiveTaskPhase::Running,
    );
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    let active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(task_id))
        .expect("resumed run");
    assert_eq!(active.phase, super::scheduler::ActiveTaskPhase::Running);
    let store = ArtifactStore::open(&root, task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_ne!(metadata.status, TaskStatus::Blocked);
    assert_eq!(metadata.labels, vec!["bug"]);
    assert!(metadata.depends_on.is_empty());
    assert_eq!(fs::read_to_string(legacy_audit).unwrap(), "{legacy audit");
}

#[tokio::test]
async fn dashboard_resume_git_conflict_blocked_run_enqueues_without_confirmation() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("queued resume {task_id}").as_str())
    );
    let active = app
        .active_tasks
        .values()
        .find(|active| {
            active.task_id == Some(task_id)
                && active.phase == super::scheduler::ActiveTaskPhase::Queued
        })
        .expect("queued resume");
    assert!(active.detached);
    assert_eq!(active.tab_id, None);
    let store = ArtifactStore::open(&root, task_id).unwrap();
    assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
}

#[tokio::test]
async fn dashboard_resume_stale_head_blocked_run_resets_step_before_queueing() {
    let (_temp, root) = temp_root();
    let run = stale_head_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("queued resume {task_id}").as_str())
    );
    let active = app
        .active_tasks
        .values()
        .find(|active| {
            active.task_id == Some(task_id)
                && active.phase == super::scheduler::ActiveTaskPhase::Queued
        })
        .expect("queued resume");
    assert!(active.detached);
    assert_eq!(active.tab_id, None);
    let store = ArtifactStore::open(&root, task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    let review = metadata.step("review").unwrap();
    assert_eq!(review.status, StepStatus::Pending);
    assert_eq!(review.error, None);
    assert_eq!(review.artifact, None);
    assert_eq!(
        review.retry_state.lifecycle_refresh_stale_head_retries_used,
        1
    );
}

#[tokio::test]
async fn resume_reuses_active_task_tab_context() {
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
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_pane_tab_id(), Some(output_tab_id));
    let MainTabKind::ActiveTask(tab) = active_tab_kind(&app).unwrap() else {
        panic!("expected active task tab");
    };
    let task_key = tab.task_key.unwrap();
    assert_eq!(tab.task_id, Some(task_id));
    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.tab_id, Some(output_tab_id));
    assert!(!active.detached);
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
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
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
fn current_directory_target_is_prefilled() {
    let AppFixture { workspace, app } = AppFixture::new();
    let root = workspace.root.clone();

    assert_eq!(app.base_dir, root);
    assert_eq!(app.target_input, root.to_string());
}

#[test]
fn nested_git_directory_preserves_launch_dir_and_repo_state() {
    let (_temp, root) = temp_git_root();
    let nested = root.join("src/nested");
    fs::create_dir_all(&nested).unwrap();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    write_task(
        &root,
        "repo-state-run",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let queue_item = test_queue_item("repo-state-queue");
    QueueStore::new(root.clone())
        .write_item(&queue_item)
        .unwrap();

    let app = test_app(nested.clone());

    assert_eq!(
        fs::canonicalize(app.base_dir.as_std_path()).unwrap(),
        fs::canonicalize(nested.as_std_path()).unwrap()
    );
    assert_eq!(
        fs::canonicalize(app.state_dir.as_std_path()).unwrap(),
        fs::canonicalize(root.as_std_path()).unwrap()
    );
    assert_eq!(
        app.git_dir
            .as_ref()
            .map(|path| fs::canonicalize(path.as_std_path()).unwrap()),
        Some(fs::canonicalize(root.as_std_path()).unwrap())
    );
    assert_eq!(app.explorer.root, app.base_dir);
    assert_eq!(app.target_input, app.base_dir.to_string());
    assert_eq!(app.icon_mode, IconMode::Ascii);
    assert!(
        app.recent_tasks
            .iter()
            .any(|run| run.metadata.workflow_id == "repo-state-run")
    );
    assert!(app.queue_items.iter().any(|item| item.id == queue_item.id));
}

#[test]
fn nested_pooled_worktree_directory_uses_owner_state_and_worktree_git_root() {
    let (_temp, root) = temp_git_root();
    let repo = GitRepo::require(&root).unwrap();
    let worktree = repo
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")
        .unwrap();
    let nested = worktree.join("src/nested");
    fs::create_dir_all(&nested).unwrap();
    write_tui_config(&root, r#"{"icons":"ascii"}"#);
    write_task(
        &root,
        "owner-state-run",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let queue_item = test_queue_item("owner-state-queue");
    QueueStore::new(root.clone())
        .write_item(&queue_item)
        .unwrap();

    let app = test_app(nested.clone());

    assert_same_path(&app.base_dir, &nested);
    assert_same_path(&app.state_dir, &root);
    assert_eq!(
        app.git_dir
            .as_deref()
            .map(|path| { fs::canonicalize(path.as_std_path()).unwrap() }),
        Some(fs::canonicalize(worktree.as_std_path()).unwrap())
    );
    assert_eq!(app.explorer.root, app.base_dir);
    assert_eq!(app.target_input, app.base_dir.to_string());
    assert_eq!(app.icon_mode, IconMode::Ascii);
    assert!(
        app.recent_tasks
            .iter()
            .any(|run| run.metadata.workflow_id == "owner-state-run")
    );
    assert!(app.queue_items.iter().any(|item| item.id == queue_item.id));
}

#[test]
fn terminal_and_interactive_launches_follow_current_target() {
    let (_temp, root) = temp_git_root();
    let first_target = root.join("crates/one");
    let second_target = root.join("crates/two");
    fs::create_dir_all(&first_target).unwrap();
    fs::create_dir_all(&second_target).unwrap();
    let args_path = root.join("launch-args.txt");
    let input_path = root.join("launch-input.bin");
    let exe = build_fake_interactive_recorder(&root, "launch-cwd", &args_path, &input_path);
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    clear_startup_tab(&mut app);

    app.target_input = first_target.to_string();
    app.open_process_tab(
        ProcessCommandSpec {
            title: "fake terminal".to_owned(),
            command: exe.clone(),
            args: Vec::new(),
            transcript_slug: "fake-terminal".to_owned(),
            transcript_header_command: "fake terminal".to_owned(),
            refresh_git_on_exit: false,
        },
        &app_tx,
    )
    .unwrap();
    let process = match &app.tabs[app.active_tab].kind {
        MainTabKind::Process(tab) => tab,
        _ => panic!("expected process tab"),
    };
    assert_same_path(&process.cwd, &first_target);
    assert!(process.transcript_path.starts_with(forgra_root(&root)));

    app.target_input = second_target.to_string();
    app.open_interactive_tab(
        AvailableInteractiveHarness {
            harness: InteractiveHarness::Claude,
            command_path: exe.clone(),
        },
        InteractiveLaunchOptions {
            prompt: String::new(),
            skill: None,
            preset: InteractivePreset::Default,
            harness_options: HarnessOptions::default(),
            image_attachments: Vec::new(),
        },
        &app_tx,
    )
    .unwrap();
    let interactive = match &app.tabs[app.active_tab].kind {
        MainTabKind::Interactive(tab) => tab,
        _ => panic!("expected interactive tab"),
    };
    assert_same_path(&interactive.cwd, &second_target);
    assert!(interactive.transcript_path.starts_with(forgra_root(&root)));

    app.open_process_tab(
        ProcessCommandSpec {
            title: "fake git".to_owned(),
            command: exe,
            args: Vec::new(),
            transcript_slug: "fake-git".to_owned(),
            transcript_header_command: "fake git".to_owned(),
            refresh_git_on_exit: true,
        },
        &app_tx,
    )
    .unwrap();
    let git_process = match &app.tabs[app.active_tab].kind {
        MainTabKind::Process(tab) => tab,
        _ => panic!("expected git process tab"),
    };
    assert_same_path(&git_process.cwd, &root);

    app.kill_all_interactive_tabs();
    app.kill_all_process_tabs();
}

#[test]
fn recent_tasks_load_sorted_by_updated_at() {
    let (_temp, root) = temp_root();
    write_task(
        &root,
        "older",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_task(
        &root,
        "newer",
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
    );

    let app = test_app(root);

    assert_eq!(app.recent_tasks[0].metadata.workflow_id, "newer");
    assert_eq!(app.recent_tasks[1].metadata.workflow_id, "older");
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
    let manifest = super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::scheduler::write_tui_launch_manifest(&task_root(&root, running_a), &manifest).unwrap();
    super::scheduler::write_tui_launch_manifest(&task_root(&root, running_b), &manifest).unwrap();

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
    assert!(super::scheduler::tui_launch_manifest_path(&task_root(&root, running_a)).exists());
    assert!(super::scheduler::tui_launch_manifest_path(&task_root(&root, running_b)).exists());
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
fn task_transcript_saved_codex_jsonl_is_displayed_as_terminal_text() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let started = serde_json::to_string(&serde_json::json!({
        "type": "item.started",
        "item": {
            "type": "command_execution",
            "command": "cargo test"
        }
    }))
    .unwrap();
    let completed = serde_json::to_string(&serde_json::json!({
        "type": "item.completed",
        "item": {
            "type": "command_execution",
            "command": "cargo test",
            "aggregated_output": "ok\n",
            "exit_code": 0
        }
    }))
    .unwrap();
    fs::write(store.transcript_path(), format!("{started}\n{completed}\n")).unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    let visible = task_transcript_text_for(&run);

    assert_eq!(visible.matches("$ cargo test").count(), 1);
    assert!(visible.contains("ok"));
    assert!(visible.contains("exit/status 0"));
    assert!(!visible.contains(r#""type":"item.started""#));
    assert!(!visible.contains("aggregated_output"));
}

#[test]
fn task_output_evidence_uses_bounded_large_log_checks() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 0,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.stdout_path("plan").parent().unwrap()).unwrap();
    fs::write(store.stdout_path("plan"), vec![0xff; 8 * 1024]).unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    let entries = task_output_entries(&run, &BTreeSet::from(["plan".to_owned()]));

    assert_eq!(task_output_folder_labels(&entries), vec!["plan".to_owned()]);
    assert!(matches!(
        entries.last(),
        Some(TaskOutputEntry::LiveTranscript { step_id }) if step_id == "plan"
    ));
}

#[test]
fn task_tab_defaults_to_merged_transcript_output() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_logs("plan", "raw log tail", "").unwrap();
    fs::write(store.transcript_path(), "human transcript\n").unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 100, 24);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
    ));
    assert_eq!(app.tab_title(&app.tabs[app.active_tab]), "Artifacts: test");
    assert!(text.contains("human transcript"));
    assert!(!text.contains("Metadata"));
    assert!(!text.contains("Steps"));
    assert!(!text.contains("Artifact / patch"));
    assert!(!text.contains("raw log tail"));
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
fn dashboard_enter_opens_merged_output_for_recent_task() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_logs("plan", "dashboard raw log tail", "")
        .unwrap();
    let task_id = metadata.id;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    render_to_text(&mut app, 120, 28);
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
    );
    let text = render_to_text(&mut app, 120, 28);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
    ));
    assert!(text.contains("dashboard raw log tail"));
    assert!(!text.contains("Artifact / patch"));
    assert!(!text.contains("Metadata"));
}

#[test]
fn dashboard_l_shortcut_does_not_open_label_editor_for_recent_task() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(store.transcript_path(), "saved dashboard transcript\n").unwrap();
    let task_id = metadata.id;
    metadata.labels = vec!["review".to_owned()];
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    let text = render_to_text(&mut app, 120, 28);
    assert!(text.contains("#review"));
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE),
        &app_tx,
    );
    let text = render_to_text(&mut app, 120, 30);

    assert!(app.task_label_editor.is_none());
    assert!(!text.contains("Labels"));
}

#[test]
fn dashboard_active_cards_hide_terminal_action_and_t_shortcut_opens_live_output() {
    let ChannelAppFixture {
        workspace: _workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "active dashboard run");
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 140, 28);

    assert!(!text.contains(" term "));
    assert!(!text.contains("[open]"));
    assert!(!text.contains("[log]"));
    assert!(app.layout.main_content_hits.iter().any(|hit| {
        matches!(hit.kind, MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Active(key),
            action: DashboardCardAction::Abort,
        } if key == task_key)
    }));
    assert!(app.layout.main_content_hits.iter().all(|hit| {
        !matches!(hit.kind, MainContentHitKind::DashboardAction {
            selection: TaskCardSelection::Active(key),
            action,
        } if key == task_key && action != DashboardCardAction::Abort)
    }));

    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.error_message.is_none());
    assert!(app.task_label_editor.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));

    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.error_message.is_none());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab)) if tab.task_key == Some(task_key)
    ));
}

#[test]
fn dashboard_output_auto_places_and_reuses_global_tab() {
    let (_temp, root) = temp_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "dashboard-open", TaskStatus::Completed);
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    render_to_text(&mut app, 160, 34);
    let dashboard_tab_id = app.active_pane_tab_id().unwrap();
    let dashboard_pane_id = app.active_pane_id;
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
        &app_tx,
    );
    render_to_text(&mut app, 160, 34);
    let details_tab_id = app.active_pane_tab_id().unwrap();
    let details_pane_id = app.active_pane_id;

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_ne!(details_pane_id, dashboard_pane_id);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id && tab.mode == TaskTabMode::Output
    ));

    app.activate_tab_by_id(dashboard_tab_id);
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));
    render_to_text(&mut app, 160, 34);
    let card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            card.area.x,
            card.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            card.area.x,
            card.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.active_pane_tab_id(), Some(details_tab_id));
    assert_eq!(app.active_pane_id, details_pane_id);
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
fn task_output_browser_lists_prompt_transcript_and_artifacts() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        StepTaskMetadata {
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/implement.json".to_owned()),
            patch: Some("patches/implement.patch".to_owned()),
            auxiliary_artifacts: vec![
                StepAuxiliaryArtifact {
                    label: "attempt-01/prompt.md".to_owned(),
                    path: "artifacts/implement/attempt-01/prompt.md".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Prompt,
                },
                StepAuxiliaryArtifact {
                    label: "attempt-01/output.json".to_owned(),
                    path: "artifacts/implement/attempt-01/output.json".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Output,
                },
                StepAuxiliaryArtifact {
                    label: "attempt-01/patch.patch".to_owned(),
                    path: "artifacts/implement/attempt-01/patch.patch".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Output,
                },
                StepAuxiliaryArtifact {
                    label: "implement transcript".to_owned(),
                    path: "artifacts/implement-transcript.md".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Transcript,
                },
            ],
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: Some("hidden failure".to_owned()),
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("plan", "plan prompt").unwrap();
    store.write_prompt("implement", "implement prompt").unwrap();
    store
        .write_markdown_artifact("plan", "# Plan\n- one")
        .unwrap();
    fs::write(
        store.artifact_path("implement"),
        format!(
            "{{\n  \"summary\": \"implementation artifact\",\n  \"lines\": [\n{}\n  ]\n}}\n",
            (0..80)
                .map(|index| format!("    \"implementation line {index}\""))
                .collect::<Vec<_>>()
                .join(",\n")
        ),
    )
    .unwrap();
    fs::create_dir_all(store.root().join("patches")).unwrap();
    fs::write(
        store.root().join("patches").join("implement.patch"),
        "diff --git a/file b/file\n",
    )
    .unwrap();
    let archived_attempt_dir = store
        .root()
        .join("artifacts")
        .join("implement")
        .join("attempt-01");
    fs::create_dir_all(&archived_attempt_dir).unwrap();
    fs::write(archived_attempt_dir.join("prompt.md"), "archived prompt").unwrap();
    fs::write(
        archived_attempt_dir.join("output.json"),
        "{\"summary\":\"archived output\"}\n",
    )
    .unwrap();
    fs::write(
        archived_attempt_dir.join("patch.patch"),
        "diff --git a/old b/old\n",
    )
    .unwrap();
    fs::write(
        store.transcript_artifact_path("implement"),
        "# Implement Transcript\n\n## Attempt 1\n\nhuman implementation transcript\n",
    )
    .unwrap();
    fs::write(
        store.transcript_path(),
        (0..40)
            .map(|index| format!("transcript line {index}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let task_id = metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let buffer = render_to_buffer(&mut app, 180, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Artifacts"));
    assert!(text.contains("plan"));
    assert!(text.contains("implement"));
    assert!(text.contains("prompt.md"));
    assert!(text.contains("output.json"));
    assert!(text.contains("transcript.md"));
    assert!(text.contains("patch.patch"));
    assert!(text.contains("attempt-01/prompt.md"));
    assert!(text.contains("attempt-01/output.json"));
    assert!(text.contains("attempt-01/patch.patch"));
    assert!(!text.contains("User prompt"));
    assert!(!text.contains("implement transcript"));
    assert!(!text.contains("transcript line 39"));
    assert!(!text.contains("Metadata"));

    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &app_tx);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.output_scroll == 0
    ));
    let scroll_before = active_task_tab_scroll(&app).unwrap();

    let buffer = render_to_buffer(&mut app, 130, 24);
    let text = buffer_to_text(&buffer);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.output_focus == TaskOutputFocus::Content
                && tab.selected_output == 6
                && tab.scroll == scroll_before
    ));
    assert!(text.contains("plan"));
    assert!(text.contains("implement"));
    assert!(!text.contains("artifacts/plan.md"));
    assert!(!text.contains("artifacts/implement.json"));
    assert!(!text.contains("# Plan"));
    assert!(!text.contains("patches/implement.patch"));
    assert!(!text.contains("hidden failure"));
    assert!(!text.contains("attempts"));

    let prompt = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(2))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        prompt.area.x,
        prompt.area.y,
    ));
    let text = render_to_text(&mut app, 130, 24);
    assert!(text.contains("implement prompt"));

    let implement = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(6))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        implement.area.x,
        implement.area.y,
    ));
    let text = render_to_text(&mut app, 130, 24);
    assert!(text.contains("implementation"));

    let implement_transcript = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(7))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        implement_transcript.area.x,
        implement_transcript.area.y,
    ));
    let text = render_to_text(&mut app, 130, 24);
    assert!(text.contains("Attempt 1"));
    assert!(text.contains("human implementation transcript"));

    let implement = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(6))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        implement.area.x,
        implement.area.y,
    ));

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
    );
    let preview_scroll_after_key = match active_tab_kind(&app) {
        Some(MainTabKind::Task(tab)) => {
            assert_eq!(tab.scroll, scroll_before);
            assert!(tab.output_scroll > 0);
            tab.output_scroll
        }
        _ => panic!("expected task tab"),
    };
    render_to_text(&mut app, 130, 24);
    let tab_id = app.active_pane_tab_id().unwrap();
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("artifact preview area");
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        preview_area.x,
        preview_area.y,
    ));
    let preview_scroll_after_mouse = match active_tab_kind(&app) {
        Some(MainTabKind::Task(tab)) => {
            assert_eq!(tab.scroll, scroll_before);
            assert!(tab.output_scroll > preview_scroll_after_key);
            tab.output_scroll
        }
        _ => panic!("expected task tab"),
    };
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.scroll == scroll_before && tab.output_scroll == preview_scroll_after_mouse
    ));

    let folder = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    let text = render_to_text(&mut app, 130, 24);
    assert!(!text.contains("prompt.md"));
    assert!(!text.contains("output.json"));
}

#[test]
fn task_output_browser_omits_uncontained_artifact_paths() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/output.json".to_owned()),
        patch: Some("patches/patch.patch".to_owned()),
        auxiliary_artifacts: vec![
            StepAuxiliaryArtifact {
                label: "valid.json".to_owned(),
                path: "artifacts/valid.json".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
            StepAuxiliaryArtifact {
                label: "missing.json".to_owned(),
                path: "artifacts/missing.json".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
            StepAuxiliaryArtifact {
                label: "parent.json".to_owned(),
                path: "artifacts/../parent.json".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
            StepAuxiliaryArtifact {
                label: "root-only".to_owned(),
                path: "artifacts".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
        ],
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(store.artifact_path("output"), "{}\n").unwrap();
    fs::write(store.root().join("artifacts").join("valid.json"), "{}\n").unwrap();
    fs::write(store.root().join("patches").join("patch.patch"), "diff\n").unwrap();

    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let absolute_escape = outside.join("absolute.json");
    fs::write(&absolute_escape, "{}\n").unwrap();
    metadata.steps[0]
        .auxiliary_artifacts
        .push(StepAuxiliaryArtifact {
            label: "absolute.json".to_owned(),
            path: absolute_escape.to_string(),
            kind: StepAuxiliaryArtifactKind::Output,
        });

    let symlink_escape_active =
        create_dir_symlink_if_supported(&outside, &store.root().join("artifacts").join("linked"));
    if symlink_escape_active {
        fs::write(outside.join("linked.json"), "{}\n").unwrap();
        metadata.steps[0]
            .auxiliary_artifacts
            .push(StepAuxiliaryArtifact {
                label: "linked.json".to_owned(),
                path: "artifacts/linked/linked.json".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            });
    }

    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };
    let entries = task_output_entries(&run, &BTreeSet::from(["implement".to_owned()]));
    let files = task_output_file_labels_and_paths(&entries);

    assert!(
        files
            .iter()
            .any(|(_, path)| path == "artifacts/output.json")
    );
    assert!(files.iter().any(|(_, path)| path == "artifacts/valid.json"));
    assert!(
        files
            .iter()
            .any(|(_, path)| path == "artifacts/missing.json")
    );
    assert!(files.iter().any(|(_, path)| path == "patches/patch.patch"));
    assert!(!files.iter().any(|(_, path)| path.contains("..")));
    assert!(!files.iter().any(|(_, path)| path == "artifacts"));
    assert!(
        !files
            .iter()
            .any(|(_, path)| path == absolute_escape.as_str())
    );
    if symlink_escape_active {
        assert!(
            !files
                .iter()
                .any(|(_, path)| path == "artifacts/linked/linked.json")
        );
    }
}

#[test]
fn task_output_browser_uses_execution_order_folders_for_new_tasks() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        StepTaskMetadata {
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: Some(now),
            completed_at: Some(now),
        },
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 2,
            worktree: None,
            artifact: Some("artifacts/implement.json".to_owned()),
            patch: Some("patches/implement.patch".to_owned()),
            auxiliary_artifacts: vec![
                StepAuxiliaryArtifact {
                    label: "attempt-01/prompt.md".to_owned(),
                    path: "artifacts/implement/attempt-01/prompt.md".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Prompt,
                },
                StepAuxiliaryArtifact {
                    label: "attempt-01/output.json".to_owned(),
                    path: "artifacts/implement/attempt-01/output.json".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Output,
                },
                StepAuxiliaryArtifact {
                    label: "attempt-01/patch.patch".to_owned(),
                    path: "artifacts/implement/attempt-01/patch.patch".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Output,
                },
                StepAuxiliaryArtifact {
                    label: "implement transcript".to_owned(),
                    path: "artifacts/implement-transcript.md".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Transcript,
                },
                StepAuxiliaryArtifact {
                    label: "attempt-01/transcript.md".to_owned(),
                    path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Transcript,
                },
                StepAuxiliaryArtifact {
                    label: "attempt-02/transcript.md".to_owned(),
                    path: "artifacts/implement/attempt-02/transcript.md".to_owned(),
                    kind: StepAuxiliaryArtifactKind::Transcript,
                },
                StepAuxiliaryArtifact {
                    label: "harness-invocations.json".to_owned(),
                    path: "artifacts/implement-harness-invocations.json".to_owned(),
                    kind: StepAuxiliaryArtifactKind::HarnessInvocation,
                },
            ],
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: Some(now),
            completed_at: Some(now),
        },
        StepTaskMetadata {
            id: "checks".to_owned(),
            harness: None,
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/checks.json".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: Some(now),
            completed_at: Some(now),
        },
    ];
    metadata.step_executions = vec![
        StepExecutionRecord {
            sequence: 1,
            execution_dir: "01-plan".to_owned(),
            step_id: "plan".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            sequence: 2,
            execution_dir: "02-implement".to_owned(),
            step_id: "implement".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            sequence: 3,
            execution_dir: "03-checks".to_owned(),
            step_id: "checks".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            sequence: 4,
            execution_dir: "04-implement".to_owned(),
            step_id: "implement".to_owned(),
            attempt: 2,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("implement", "current prompt").unwrap();
    store.write_markdown_artifact("plan", "# Plan\n").unwrap();
    fs::write(
        store.artifact_path("implement"),
        "{\"summary\":\"current\"}\n",
    )
    .unwrap();
    fs::write(store.artifact_path("checks"), "{\"passed\":true}\n").unwrap();
    fs::create_dir_all(store.root().join("patches")).unwrap();
    fs::write(
        store.root().join("patches").join("implement.patch"),
        "diff --git a/new b/new\n",
    )
    .unwrap();
    let attempt_1 = store.root().join("artifacts/implement/attempt-01");
    fs::create_dir_all(&attempt_1).unwrap();
    fs::write(attempt_1.join("prompt.md"), "archived prompt").unwrap();
    fs::write(attempt_1.join("output.json"), "{\"summary\":\"old\"}\n").unwrap();
    fs::write(attempt_1.join("patch.patch"), "diff --git a/old b/old\n").unwrap();
    fs::write(attempt_1.join("transcript.md"), "old transcript\n").unwrap();
    let attempt_2 = store.root().join("artifacts/implement/attempt-02");
    fs::create_dir_all(&attempt_2).unwrap();
    fs::write(attempt_2.join("transcript.md"), "current transcript\n").unwrap();
    fs::write(
        store.root().join("artifacts/implement-transcript.md"),
        "aggregate transcript\n",
    )
    .unwrap();
    fs::write(
        store
            .root()
            .join("artifacts/implement-harness-invocations.json"),
        "[]\n",
    )
    .unwrap();

    let task_id = metadata.id;
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    let state = app.task_output_state_for_tab(tab_id).unwrap();

    assert_eq!(
        task_output_folder_labels(&state.entries),
        vec![
            "01-plan",
            "02-implement",
            "03-checks",
            "04-implement",
            "implement metadata",
        ]
    );
    assert_eq!(state.expanded_steps, BTreeSet::from(["exec:4".to_owned()]));
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { path, .. }) if path == "artifacts/implement.json"
    ));
    let visible_labels = task_output_entry_labels(&state.entries);
    assert!(visible_labels.iter().any(|label| label == "prompt.md"));
    assert!(visible_labels.iter().any(|label| label == "output.json"));
    assert!(visible_labels.iter().any(|label| label == "transcript.md"));
    assert!(visible_labels.iter().any(|label| label == "patch.patch"));
    assert!(
        !visible_labels
            .iter()
            .any(|label| label.contains("attempt-"))
    );
    assert!(
        !task_output_file_labels_and_paths(&state.entries)
            .iter()
            .any(|(_, path)| path == "artifacts/implement-transcript.md")
    );

    let retry_entries = task_output_entries(&run, &BTreeSet::from(["exec:2".to_owned()]));
    let retry_files = task_output_file_labels_and_paths(&retry_entries);
    assert!(retry_files.contains(&(
        "prompt.md".to_owned(),
        "artifacts/implement/attempt-01/prompt.md".to_owned(),
    )));
    assert!(retry_files.contains(&(
        "output.json".to_owned(),
        "artifacts/implement/attempt-01/output.json".to_owned(),
    )));
    assert!(retry_files.contains(&(
        "patch.patch".to_owned(),
        "artifacts/implement/attempt-01/patch.patch".to_owned(),
    )));
    assert!(retry_files.contains(&(
        "transcript.md".to_owned(),
        "artifacts/implement/attempt-01/transcript.md".to_owned(),
    )));
    assert!(
        !retry_files
            .iter()
            .any(|(label, _)| label.contains("attempt-"))
    );
}

#[test]
fn task_output_browser_renders_conflict_resolution_execution_artifacts_once() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "review".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/review.json".to_owned()),
        patch: None,
        auxiliary_artifacts: vec![
            StepAuxiliaryArtifact {
                label: "worktree_refresh_git_apply.log".to_owned(),
                path: "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_git_apply.log"
                    .to_owned(),
                kind: StepAuxiliaryArtifactKind::Log,
            },
            StepAuxiliaryArtifact {
                label: "worktree_refresh_conflict_resolution_prompt.md".to_owned(),
                path: "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_prompt.md"
                    .to_owned(),
                kind: StepAuxiliaryArtifactKind::Prompt,
            },
            StepAuxiliaryArtifact {
                label: "worktree_refresh_conflict_resolution_output.json".to_owned(),
                path: "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_output.json"
                    .to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
        ],
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: Some(now),
        completed_at: Some(now),
    }];
    metadata.step_executions = vec![
        StepExecutionRecord {
            sequence: 1,
            execution_dir: "01-review".to_owned(),
            step_id: "review".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            sequence: 2,
            execution_dir: "02-review-conflict-resolution".to_owned(),
            step_id: "review_conflict_resolution".to_owned(),
            attempt: 1,
            role: Some(HarnessRole::ConflictResolution),
            display_label: Some("review-conflict-resolution".to_owned()),
            artifact_paths: vec![
                "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_git_apply.log"
                    .to_owned(),
                "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_prompt.md"
                    .to_owned(),
                "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_output.json"
                    .to_owned(),
                "artifacts/review_conflict_resolution/attempt-01/transcript.md".to_owned(),
            ],
            started_at: now,
            completed_at: Some(now),
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(store.artifact_path("review"), "{\"verdict\":\"pass\"}\n").unwrap();
    for path in [
        "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_git_apply.log",
        "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_prompt.md",
        "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_output.json",
        "artifacts/review_conflict_resolution/attempt-01/transcript.md",
    ] {
        let path = store.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "artifact\n").unwrap();
    }
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    let entries = task_output_entries(
        &run,
        &BTreeSet::from(["exec:1".to_owned(), "exec:2".to_owned()]),
    );
    assert_eq!(
        task_output_folder_labels(&entries),
        vec!["01-review", "02-review-conflict-resolution"]
    );
    let parent_entries = task_output_entries(&run, &BTreeSet::from(["exec:1".to_owned()]));
    let parent_files = task_output_file_labels_and_paths(&parent_entries);
    assert!(parent_files.contains(&("output.json".to_owned(), "artifacts/review.json".to_owned())));
    assert!(
        !parent_files
            .iter()
            .any(|(_, path)| path.contains("conflict_resolution")
                || path.ends_with("worktree_refresh_git_apply.log"))
    );

    let resolver_entries = task_output_entries(&run, &BTreeSet::from(["exec:2".to_owned()]));
    let resolver_files = task_output_file_labels_and_paths(&resolver_entries);
    assert!(resolver_files.contains(&(
        "worktree_refresh_git_apply.log".to_owned(),
        "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_git_apply.log".to_owned(),
    )));
    assert!(resolver_files.contains(&(
        "worktree_refresh_conflict_resolution_prompt.md".to_owned(),
        "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_prompt.md"
            .to_owned(),
    )));
    assert!(resolver_files.contains(&(
        "worktree_refresh_conflict_resolution_output.json".to_owned(),
        "artifacts/review_conflict_resolution/attempt-01/worktree_refresh_conflict_resolution_output.json"
            .to_owned(),
    )));
    assert!(resolver_files.contains(&(
        "transcript.md".to_owned(),
        "artifacts/review_conflict_resolution/attempt-01/transcript.md".to_owned(),
    )));
}

#[test]
fn task_output_browser_collapses_single_attempt_generic_and_attempt_transcripts() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![
            StepAuxiliaryArtifact {
                label: "implement transcript".to_owned(),
                path: "artifacts/implement-transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/transcript.md".to_owned(),
                path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
        ],
    );
    fs::write(
        store.transcript_artifact_path("implement"),
        "generic transcript\n",
    )
    .unwrap();
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(&attempt_path, "attempt transcript\n").unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    let entries = app.task_output_state_for_tab(tab_id).unwrap().entries;
    let labels = task_output_entry_labels(&entries);

    assert_eq!(
        labels
            .iter()
            .filter(|label| label.as_str() == "transcript.md")
            .count(),
        1
    );
    assert!(
        !labels
            .iter()
            .any(|label| label == "attempt-01/transcript.md")
    );
    assert_eq!(
        task_output_file_labels_and_paths(&entries)
            .into_iter()
            .filter(|(label, _)| label == "transcript.md")
            .collect::<Vec<_>>(),
        vec![(
            "transcript.md".to_owned(),
            "artifacts/implement-transcript.md".to_owned()
        )]
    );
}

#[test]
fn task_output_browser_labels_single_attempt_archived_transcript_as_generic() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "attempt-01/transcript.md".to_owned(),
            path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(&attempt_path, "only attempt transcript\n").unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    let entries = app.task_output_state_for_tab(tab_id).unwrap().entries;
    let labels = task_output_entry_labels(&entries);

    assert_eq!(labels, vec!["transcript.md"]);
    assert_eq!(
        task_output_file_labels_and_paths(&entries),
        vec![(
            "transcript.md".to_owned(),
            "artifacts/implement/attempt-01/transcript.md".to_owned()
        )]
    );
    assert!(
        store
            .root()
            .join("artifacts/implement/attempt-01/transcript.md")
            .is_file()
    );

    let text = render_to_text(&mut app, 100, 18);
    assert!(text.contains("only attempt transcript"));
}

#[test]
fn task_output_transcript_artifact_first_open_scrolls_to_tail() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "implement transcript".to_owned(),
            path: "artifacts/implement-transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    fs::write(
        store.transcript_artifact_path("implement"),
        transcript_artifact_fixture("artifact transcript line", 80),
    )
    .unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let text = render_to_text(&mut app, 120, 18);

    assert!(active_task_output_scroll(&app).is_some_and(|scroll| scroll > 0));
    assert!(text.contains("transcript line 79"), "{text}");
    assert!(!text.contains("transcript line 00"), "{text}");
}

#[test]
fn task_output_transcript_artifact_manual_scroll_survives_rerender_and_reselect() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "attempt-01/transcript.md".to_owned(),
            path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(
        &attempt_path,
        transcript_artifact_fixture("attempt transcript line", 80),
    )
    .unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 120, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let initial_scroll = active_task_output_scroll(&app).unwrap();
    assert!(initial_scroll > 0);

    app.scroll_task_output_content_by_id(tab_id, -1, 5);
    let manual_scroll = active_task_output_scroll(&app).unwrap();
    assert_eq!(manual_scroll, initial_scroll.saturating_sub(5));

    render_to_text(&mut app, 120, 18);
    app.activate_task_output_index(tab_id, 1);
    render_to_text(&mut app, 120, 18);

    assert_eq!(active_task_output_scroll(&app), Some(manual_scroll));
}

#[test]
fn task_output_v2_transcript_collapses_tools_and_toggles_with_keyboard_and_mouse() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "attempt-01/transcript.md".to_owned(),
            path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(
        &attempt_path,
        [
            encode_transcript_event(&TranscriptEvent::tool_output(
                Some("item/commandExecution/outputDelta".to_owned()),
                Some("cargo test".to_owned()),
                "line one\nline two\n",
            ))
            .unwrap(),
            encode_transcript_event(&TranscriptEvent::tool_call(
                "item/commandExecution/requestApproval",
                Some("command_approval".to_owned()),
                json!({ "command": "cargo test", "risk": "low" }),
                "",
            ))
            .unwrap(),
        ]
        .join(""),
    )
    .unwrap();

    let task_id = run.metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let text = render_to_text(&mut app, 120, 22);
    assert!(text.contains("+ $ cargo test"));
    assert!(text.contains("2 lines"));
    assert!(!text.contains("line one"));

    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx);
    let buffer = render_to_buffer(&mut app, 120, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("- $ cargo test"));
    assert!(text.contains("line one"));
    assert!(!text.contains("params:"));
    assert!(!text.contains("\"command\""));
    assert!(!text.contains("\"risk\""));

    let call = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TranscriptFold(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        call.area.x,
        call.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 120, 22);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("+ $ cargo test"));
    assert!(!text.contains("\"command\""));
    assert!(!text.contains("\"risk\""));
}

#[test]
fn task_output_v2_transcript_renders_context_compaction_notice_inline() {
    let (_temp, root) = temp_root();
    let (run, store) = single_step_transcript_recent_task(
        &root,
        1,
        vec![StepAuxiliaryArtifact {
            label: "attempt-01/transcript.md".to_owned(),
            path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
            kind: StepAuxiliaryArtifactKind::Transcript,
        }],
    );
    let attempt_path = store.attempt_transcript_artifact_path("implement", 1);
    fs::create_dir_all(attempt_path.parent().unwrap()).unwrap();
    fs::write(
        &attempt_path,
        encode_transcript_event(
            &crate::codex_semantic::codex_context_compaction_transcript_event(),
        )
        .unwrap(),
    )
    .unwrap();

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 120, 22);

    assert!(text.contains("Context compacted"), "{text}");
    assert!(!text.contains("+ context_compaction output"), "{text}");
}

#[test]
fn active_task_v2_transcript_renders_agent_events_on_fresh_lines() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent("first"),
            },
        ),
    );
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::tool_output(
                    Some("process/outputDelta".to_owned()),
                    Some("process".to_owned()),
                    "hidden tool output\n",
                ),
            },
        ),
    );
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent("second"),
            },
        ),
    );

    let text = render_to_text(&mut app, 110, 20);

    assert!(text.contains("first"));
    assert!(text.contains("second"));
    assert!(text.contains("+ process output"));
    assert!(!text.contains("hidden tool output"));
    assert!(text.find("first").unwrap() < text.find("+ process output").unwrap());
    assert!(text.find("+ process output").unwrap() < text.find("second").unwrap());
}

#[test]
fn active_task_v2_transcript_renders_context_compaction_notice_inline() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: crate::codex_semantic::codex_context_compaction_transcript_event(),
            },
        ),
    );

    let text = render_to_text(&mut app, 110, 20);

    assert!(text.contains("Context compacted"), "{text}");
    assert!(!text.contains("+ context_compaction output"), "{text}");
}

#[test]
fn active_task_semantic_transcript_bounds_long_streams_with_marker() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.side_panel_visible = false;
    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "test");

    for index in 0..(SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 5) {
        app.handle_task_event(
            task_key,
            TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                    step_id: "implement".to_owned(),
                    event: TranscriptEvent::tool_output(
                        Some(format!("method-{index}")),
                        Some(format!("name-{index}")),
                        format!("semantic event {index}"),
                    ),
                },
            ),
        );
    }

    let active = app.active_tasks.get(&task_key).unwrap();
    let events = active.semantic_transcript.events();
    assert!(events.len() <= SEMANTIC_TRANSCRIPT_EVENT_LIMIT + 1);
    assert!(semantic_overflow_marker_body(&events[0]).is_some());
    assert!(
        events
            .iter()
            .any(|event| event.body().contains("semantic event 10004"))
    );
    assert!(
        !events
            .iter()
            .any(|event| event.body() == "semantic event 0")
    );

    let render = render_semantic_transcript(events, &TranscriptFoldState::default(), app.palette);
    assert!(semantic_text(&render.text).contains("Forgra omitted older live transcript events"));
}

#[test]
fn active_task_semantic_transcript_cache_reuses_and_invalidates() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    app.side_panel_visible = false;
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent("first semantic answer"),
            },
        ),
    );

    render_to_text(&mut app, 120, 20);
    let first = active_task_semantic_cache_snapshot(&app, task_key);
    render_to_text(&mut app, 120, 20);
    let reused = active_task_semantic_cache_snapshot(&app, task_key);

    assert_eq!(reused.0, first.0);
    assert_eq!(reused.1, first.1);

    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::agent(" with coalesced delta"),
            },
        ),
    );
    render_to_text(&mut app, 120, 20);
    let coalesced = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(coalesced.0.version, first.0.version);
    assert_eq!(coalesced.1, first.1 + 1);

    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "implement".to_owned(),
                event: TranscriptEvent::tool_output(
                    Some("process/outputDelta".to_owned()),
                    Some("process".to_owned()),
                    "tool body\n",
                ),
            },
        ),
    );
    render_to_text(&mut app, 120, 20);
    let appended = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(appended.0.version, coalesced.0.version);
    assert_eq!(appended.1, coalesced.1 + 1);

    app.toggle_transcript_fold(tab_id, 1);
    render_to_text(&mut app, 120, 20);
    let folded = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(folded.0.fold_signature, appended.0.fold_signature);
    assert_eq!(folded.1, appended.1 + 1);

    render_to_text(&mut app, 90, 20);
    let resized = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(resized.0.viewport_width, folded.0.viewport_width);
    assert_eq!(resized.1, folded.1 + 1);

    app.palette.text = Color::Yellow;
    render_to_text(&mut app, 90, 20);
    let rethemed = active_task_semantic_cache_snapshot(&app, task_key);
    assert_ne!(rethemed.0.palette, resized.0.palette);
    assert_eq!(rethemed.1, resized.1 + 1);
}

#[test]
fn task_output_browser_shows_attempt_transcript_and_hides_raw_logs() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 2,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: vec![
            StepAuxiliaryArtifact {
                label: "implement transcript".to_owned(),
                path: "artifacts/implement-transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/transcript.md".to_owned(),
                path: "artifacts/implement/attempt-01/transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-02/transcript.md".to_owned(),
                path: "artifacts/implement/attempt-02/transcript.md".to_owned(),
                kind: StepAuxiliaryArtifactKind::Transcript,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/stdout.log".to_owned(),
                path: "artifacts/implement/attempt-01/stdout.log".to_owned(),
                kind: StepAuxiliaryArtifactKind::Log,
            },
            StepAuxiliaryArtifact {
                label: "attempt-01/stderr.log".to_owned(),
                path: "artifacts/implement/attempt-01/stderr.log".to_owned(),
                kind: StepAuxiliaryArtifactKind::Log,
            },
        ],
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(
        store.transcript_artifact_path("implement"),
        "aggregate transcript\n",
    )
    .unwrap();
    let attempt_dir = store
        .root()
        .join("artifacts")
        .join("implement")
        .join("attempt-01");
    fs::create_dir_all(&attempt_dir).unwrap();
    fs::write(
        attempt_dir.join("transcript.md"),
        format!(
            "{}visible stdout\n{}{}visible stderr\n{}",
            crate::artifacts::TRANSCRIPT_STDOUT_MARKER,
            crate::artifacts::TRANSCRIPT_END_MARKER,
            crate::artifacts::TRANSCRIPT_STDERR_MARKER,
            crate::artifacts::TRANSCRIPT_END_MARKER
        ),
    )
    .unwrap();
    fs::write(attempt_dir.join("stdout.log"), "raw stdout\n").unwrap();
    fs::write(attempt_dir.join("stderr.log"), "raw stderr\n").unwrap();
    let attempt_2_dir = store
        .root()
        .join("artifacts")
        .join("implement")
        .join("attempt-02");
    fs::create_dir_all(&attempt_2_dir).unwrap();
    fs::write(
        attempt_2_dir.join("transcript.md"),
        format!(
            "{}second stdout\n{}",
            crate::artifacts::TRANSCRIPT_STDOUT_MARKER,
            crate::artifacts::TRANSCRIPT_END_MARKER
        ),
    )
    .unwrap();
    store
        .write_logs("implement", "latest stdout\n", "latest stderr\n")
        .unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(
        labels
            .iter()
            .any(|label| label == "attempt-01/transcript.md")
    );
    assert!(
        labels
            .iter()
            .any(|label| label == "attempt-02/transcript.md")
    );
    assert!(!labels.iter().any(|label| label == "transcript.md"));
    assert!(!labels.iter().any(|label| label == "stdout.log"));
    assert!(!labels.iter().any(|label| label == "stderr.log"));

    let buffer = render_to_buffer(&mut app, 120, 18);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("visible stdout"));
    assert!(text.contains("visible stderr"));
    assert!(!text.contains("forgra:transcript"));
    assert!(!text.contains("1 visible stdout"));
    assert!(!text.contains("2 visible stderr"));
    let stdout_pos = text_position(&buffer, "visible stdout").expect("stdout text");
    let stderr_pos = text_position(&buffer, "visible stderr").expect("stderr text");
    assert_eq!(buffer[stdout_pos].fg, app.palette.accent);
    assert_eq!(buffer[stderr_pos].fg, app.palette.warning);
    assert_ne!(buffer[stdout_pos].fg, buffer[stderr_pos].fg);
}

#[test]
fn task_output_actions_render_icons_by_mode_without_selection_marker() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.json",
        "{\"summary\":\"raw\"}\n",
    );
    let task_id = run.metadata.id;

    for (mode, folder_icon, copy_icon) in [
        (IconMode::Ascii, "[D]", "c"),
        (IconMode::Unicode, "📁", "⧉"),
        (IconMode::Nerd, "", ""),
    ] {
        let mut app = test_app(root.clone());
        app.icon_mode = mode;
        app.recent_tasks = vec![run.clone()];
        app.open_task_tab(task_id);

        let buffer = render_to_buffer(&mut app, 130, 18);
        let text = buffer_to_text(&buffer);
        let tab_id = app.active_pane_tab_id().unwrap();
        assert!(text.contains(folder_icon), "{mode:?}\n{text}");
        assert!(text.contains(copy_icon), "{mode:?}\n{text}");

        let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
        let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
        assert!(folder.enabled, "{mode:?}");
        assert!(copy.enabled, "{mode:?}");
        assert_eq!(buffer[(folder.area.x, folder.area.y)].fg, app.palette.text);
        assert_eq!(buffer[(copy.area.x, copy.area.y)].fg, app.palette.text);

        let output = main_hit(&app, |kind| {
            matches!(kind, MainContentHitKind::TaskOutputArtifact(1))
        });
        let preview_area = app
            .task_artifact_preview_area_for_tab(tab_id)
            .expect("artifact preview area");
        assert_eq!(
            folder.area.x.saturating_add(folder.area.width),
            output.area.x.saturating_add(output.area.width),
            "{mode:?}"
        );
        assert_eq!(
            copy.area.x.saturating_add(copy.area.width),
            preview_area
                .x
                .saturating_add(preview_area.width)
                .saturating_sub(1),
            "{mode:?}"
        );
        assert_eq!(
            copy.area.width,
            UnicodeWidthStr::width(copy_icon).min(usize::from(u16::MAX)) as u16,
            "{mode:?}"
        );
        let row_prefix = buffer_row_text(&buffer, output.area.y, output.area.x, 2);
        assert_ne!(row_prefix, "> ", "{mode:?}\n{text}");
    }
}

#[test]
fn task_output_actions_render_and_ignore_disabled_hits() {
    let (_temp, root) = temp_root();
    take_test_clipboard_text();
    take_test_opened_artifacts_folder();
    let mut app = test_app(root);
    seed_active_task_tab(&mut app, "test");

    let buffer = render_to_buffer(&mut app, 120, 24);
    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);

    assert!(!folder.enabled);
    assert!(!copy.enabled);
    assert_eq!(buffer[(folder.area.x, folder.area.y)].fg, app.palette.muted);
    assert_eq!(buffer[(copy.area.x, copy.area.y)].fg, app.palette.muted);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        copy.area.x,
        copy.area.y,
    ));

    assert!(take_test_opened_artifacts_folder().is_none());
    assert!(take_test_clipboard_text().is_none());
    assert!(app.status_message.is_none());
    assert!(app.error_message.is_none());
}

#[test]
fn task_output_actions_open_artifacts_folder_by_mouse_and_keyboard_when_worktree_exists() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    let _worktree = retain_step_worktree(&mut run, &root, "data");
    let task_id = run.metadata.id;
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("artifacts")).unwrap();
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    assert!(folder.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert_eq!(
        take_test_opened_artifacts_folder(),
        Some(artifacts_dir.clone())
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
}

#[test]
fn task_output_actions_open_artifacts_folder_for_step_selection() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    let _worktree = retain_step_worktree(&mut run, &root, "data");
    let task_id = run.metadata.id;
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("artifacts")).unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    if let Some(MainTabKind::Task(tab)) = active_tab_kind_mut(&mut app) {
        tab.selected_output = 0;
        tab.output_focus = TaskOutputFocus::List;
    }
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    assert!(folder.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
}

#[test]
fn task_output_actions_open_artifacts_folder_when_worktree_missing() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    run.metadata.steps[0].worktree = Some(root.join("missing-worktree"));
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("artifacts")).unwrap();
    let task_id = run.metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
}

#[test]
fn task_output_actions_disable_folder_without_artifacts_even_with_worktree() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let worktree = root.join("existing-worktree");
    fs::create_dir_all(&worktree).unwrap();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "data".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: Some(worktree),
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::remove_dir(store.root().join("artifacts")).unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    assert!(!folder.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert!(take_test_opened_artifacts_folder().is_none());
    assert!(app.status_message.is_none());
    assert!(app.error_message.is_none());
}

#[test]
fn task_output_actions_open_artifacts_folder_and_copy_raw_content() {
    let (_temp, root) = temp_root();
    take_test_clipboard_text();
    take_test_opened_artifacts_folder();
    let raw = "{\"items\":[\"one\",\"two\"]}\n";
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", raw);
    let task_id = run.metadata.id;
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("artifacts")).unwrap();
    let task_dir_name = run.task_dir.file_name().unwrap().to_owned();
    run.task_dir = run.task_dir.join("..").join(task_dir_name);
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert_eq!(
        take_test_opened_artifacts_folder(),
        Some(artifacts_dir.clone())
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));

    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        copy.area.x,
        copy.area.y,
    ));
    assert_eq!(take_test_clipboard_text().as_deref(), Some(raw));
    assert_eq!(
        app.status_message.as_deref(),
        Some("copied artifact file content")
    );

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_clipboard_text().as_deref(), Some(raw));
}

#[test]
fn task_output_keyboard_actions_report_unavailable_targets() {
    let (_temp, root) = temp_root();
    let (app_tx, _) = test_channels();
    let mut app = test_app(root.clone());
    seed_active_task_tab(&mut app, "test");
    let tab_id = app.active_pane_tab_id().unwrap();

    app.handle_task_output_key(
        tab_id,
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
    );
    assert_eq!(app.error_message.as_deref(), Some("folder unavailable"));

    let (run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    if let Some(MainTabKind::Task(tab)) = active_tab_kind_mut(&mut app) {
        tab.selected_output = 0;
        tab.output_focus = TaskOutputFocus::List;
    }
    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
    );

    assert_eq!(
        app.error_message.as_deref(),
        Some("no artifact file selected")
    );
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
}

#[test]
fn task_output_copy_rejects_unreadable_too_large_and_non_utf8_files() {
    let (_temp, root) = temp_root();

    let (run, artifact_path) =
        single_artifact_recent_task(&root, "missing", "artifacts/missing.txt", "raw\n");
    fs::remove_file(artifact_path).unwrap();
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    app.copy_selected_artifact_file(tab_id);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.starts_with("Could not read file:")),
        "{:?}",
        app.error_message
    );

    let too_large = "x".repeat(FILE_SIZE_LIMIT as usize + 1);
    let (run, _) = single_artifact_recent_task(&root, "large", "artifacts/large.txt", &too_large);
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    render_to_text(&mut app, 130, 18);
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    assert!(!copy.enabled);
    app.copy_selected_artifact_file(tab_id);
    assert!(
        app.error_message.as_deref().is_some_and(|message| message
            .starts_with("selected artifact file is too large")
            && message.contains("limit 256.0 KB")),
        "{:?}",
        app.error_message
    );

    let (run, artifact_path) =
        single_artifact_recent_task(&root, "binary", "artifacts/binary.txt", "raw\n");
    fs::write(&artifact_path, [0xff, 0xfe, 0xfd]).unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    render_to_text(&mut app, 130, 18);
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    assert!(!copy.enabled);
    app.copy_selected_artifact_file(tab_id);
    assert_eq!(
        app.error_message.as_deref(),
        Some("selected artifact file is not valid UTF-8")
    );
}

#[test]
fn task_output_preview_shows_tail_for_oversized_artifact() {
    let (_temp, root) = temp_root();
    let content = format!(
        "head marker\n{}\ntail marker\n",
        "x".repeat(FILE_SIZE_LIMIT as usize + 64)
    );
    let (run, _) = single_artifact_recent_task(&root, "large", "artifacts/large.txt", &content);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);

    assert!(text.contains("Showing last 256.0 KB of"), "{text}");
    assert!(text.contains("tail marker"), "{text}");
    assert!(!text.contains("head marker"), "{text}");
    assert!(!text.contains("File is too large to preview"), "{text}");
    assert!(!copy.enabled);

    app.copy_selected_artifact_file(tab_id);
    assert!(
        app.error_message.as_deref().is_some_and(|message| message
            .starts_with("selected artifact file is too large")
            && message.contains("limit 256.0 KB")),
        "{:?}",
        app.error_message
    );
}

#[test]
fn task_output_preview_renders_complete_semantic_transcript_events_from_oversized_tail() {
    let (_temp, root) = temp_root();
    let event = encode_transcript_event(&TranscriptEvent::agent("tail semantic answer")).unwrap();
    let content = format!("{}\n{event}", "x".repeat(FILE_SIZE_LIMIT as usize + 64));
    let (run, _) = single_artifact_recent_task(&root, "plan", "artifacts/transcript.md", &content);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 130, 18);

    assert!(text.contains("Showing last 256.0 KB of"), "{text}");
    assert!(text.contains("tail semantic answer"), "{text}");
    assert!(!text.contains("forgra:transcript-v2"), "{text}");
}

#[test]
fn task_output_browser_step_folder_markers_match_explorer_icon_modes() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        StepTaskMetadata {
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/implement.json".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_markdown_artifact("plan", "# Plan").unwrap();
    fs::write(store.artifact_path("implement"), "{\"summary\":\"done\"}\n").unwrap();
    let run = RecentTask {
        metadata: metadata.clone(),
        task_dir: store.root().to_path_buf(),
    };

    for (mode, expanded_marker, collapsed_marker) in [
        (IconMode::Unicode, "▾ ", "▸ "),
        (IconMode::Nerd, "▾ ", "▸ "),
        (IconMode::Ascii, "- ", "+ "),
    ] {
        assert_eq!(tree_expansion_marker(true, true, mode), expanded_marker);
        assert_eq!(tree_expansion_marker(true, false, mode), collapsed_marker);

        let mut app = test_app(root.clone());
        app.icon_mode = mode;
        app.recent_tasks = vec![run.clone()];
        app.open_task_tab(metadata.id);

        let text = render_to_text(&mut app, 130, 18);
        assert!(
            text.contains(&format!("{collapsed_marker}plan")),
            "{mode:?}\n{text}"
        );
        assert!(
            text.contains(&format!("{expanded_marker}implement")),
            "{mode:?}\n{text}"
        );
        assert!(!text.contains("v implement"), "{mode:?}\n{text}");
        assert!(!text.contains("> plan"), "{mode:?}\n{text}");
    }
}

#[test]
fn task_output_browser_hides_steps_without_execution_evidence() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        StepTaskMetadata {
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
        StepTaskMetadata {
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
        StepTaskMetadata {
            id: "checks".to_owned(),
            harness: None,
            mode: StepMode::ReadOnly,
            status: StepStatus::Skipped,
            pending_question: None,
            attempts: 0,
            worktree: None,
            artifact: None,
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
        StepTaskMetadata {
            id: "review".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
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
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "# Plan\n- only executed step")
        .unwrap();
    fs::write(
        store.transcript_path(),
        "\n=== Harness attempt ===\nstep: plan\n\nHarness output:\n\n",
    )
    .unwrap();
    let task_id = metadata.id;
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };
    let transcript = task_transcript_text_for(&run);
    assert!(transcript.contains("Plan"));
    assert!(!transcript.contains("Implement"));
    assert!(!transcript.contains("Checks"));
    assert!(!transcript.contains("Review"));

    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let text = render_to_text(&mut app, 110, 24);

    assert!(text.contains("plan.md"), "{text}");
    assert!(text.contains("only executed step"), "{text}");
    assert!(!text.contains("v implement"), "{text}");
    assert!(!text.contains("> implement"), "{text}");
    assert!(!text.contains("v checks"), "{text}");
    assert!(!text.contains("> checks"), "{text}");
    assert!(!text.contains("v review"), "{text}");
    assert!(!text.contains("> review"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.selected_output == 1
    ));
}

#[test]
fn task_output_browser_scrolls_pretty_json_artifact_rendering() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "data".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/data.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let minified = format!(
        "{{\"items\":[{}]}}",
        (0..80)
            .map(|index| format!("\"json line {index}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    fs::write(store.artifact_path("data"), minified).unwrap();
    fs::write(store.transcript_path(), "transcript\n").unwrap();
    let task_id = metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let artifact = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        artifact.area.x,
        artifact.area.y,
    ));
    render_to_text(&mut app, 130, 18);

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
    );

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.output_scroll > 0
    ));
}

#[test]
fn task_output_browser_mouse_wheel_scrolls_selected_file_preview() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/implement.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(
        store.artifact_path("implement"),
        format!(
            "{{\"lines\":[{}]}}\n",
            (0..80)
                .map(|index| format!("\"preview line {index}\""))
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
    .unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("task output content area");

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        preview_area.x,
        preview_area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab))
            if tab.selected_output == 1 && tab.scroll == 0 && tab.output_scroll > 0
    ));
}

#[test]
fn task_output_preview_cache_reused_for_scroll_bounds() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.json",
        "{\"items\":[\"one\",\"two\"]}\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let visible = app.task_output_content_viewport_height(tab_id);

    app.task_artifact_preview_cache
        .get_mut(&tab_id)
        .expect("preview cache")
        .line_count = visible + 42;

    assert_eq!(app.task_output_content_max_scroll_by_id(tab_id), 42);
}

#[test]
fn artifact_preview_window_limits_large_multiline_rendering_to_visible_rows() {
    let text = ratatui::text::Text::from(
        (0..200)
            .map(|index| ratatui::text::Line::from(format!("artifact line {index:03}")))
            .collect::<Vec<_>>(),
    );

    let window = artifact_preview_viewport_text(&text, 50, 5, 80);
    let lines = text_line_strings(&window);

    assert_eq!(lines.len(), 7);
    assert_eq!(lines.first().map(String::as_str), Some("artifact line 050"));
    assert_eq!(lines.last().map(String::as_str), Some("artifact line 056"));
    assert!(!lines.iter().any(|line| line == "artifact line 049"));
    assert!(!lines.iter().any(|line| line == "artifact line 057"));
}

#[test]
fn task_output_preview_scroll_changes_window_without_rebuilding_cache() {
    let (_temp, root) = temp_root();
    let content = (0..120)
        .map(|index| format!("scroll line {index:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.txt", &content);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let first = render_to_text(&mut app, 130, 18);
    assert!(first.contains("scroll line 000"), "{first}");
    let tab_id = app.active_pane_tab_id().unwrap();
    let key_before = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache")
        .key
        .clone();
    app.task_artifact_preview_cache
        .get_mut(&tab_id)
        .expect("preview cache")
        .line_count = 777;

    app.scroll_task_output_content_by_id(tab_id, 1, 20);
    let scrolled = render_to_text(&mut app, 130, 18);

    assert!(scrolled.contains("scroll line 020"), "{scrolled}");
    assert!(!scrolled.contains("scroll line 000"), "{scrolled}");
    let cache = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache");
    assert_eq!(cache.key, key_before);
    assert_eq!(cache.line_count, 777);
}

#[test]
fn artifact_preview_window_wraps_long_single_lines() {
    let long_line = format!("{}TAIL", "x".repeat(100));
    let text = ratatui::text::Text::from(long_line);

    let window = artifact_preview_viewport_text(&text, 0, 4, 20);
    let lines = text_line_strings(&window);

    assert_eq!(lines.len(), 6);
    assert!(
        lines
            .iter()
            .all(|line| UnicodeWidthStr::width(line.as_str()) <= 20)
    );
    assert_eq!(lines[0], "x".repeat(20));
    assert_eq!(lines[5], "TAIL");
}

#[test]
fn artifact_preview_window_scrolls_by_wrapped_visual_rows() {
    let text = ratatui::text::Text::from(vec![
        ratatui::text::Line::from("alpha beta gamma delta"),
        ratatui::text::Line::from("second line"),
    ]);

    let window = artifact_preview_viewport_text(&text, 1, 2, 12);
    let lines = text_line_strings(&window);

    assert_eq!(lines.first().map(String::as_str), Some("gamma delta"));
    assert_eq!(lines.get(1).map(String::as_str), Some("second line"));
}

#[test]
fn task_output_preview_cache_invalidates_when_artifact_file_changes() {
    let (_temp, root) = temp_root();
    let (run, artifact_path) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.json",
        "{\"items\":[\"one\",\"two\"]}\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let key_before = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache")
        .key
        .clone();
    let visible = app.task_output_content_viewport_height(tab_id);
    app.task_artifact_preview_cache
        .get_mut(&tab_id)
        .expect("preview cache")
        .line_count = visible + 100;

    fs::write(
        &artifact_path,
        "{\"items\":[\"changed\",\"with\",\"more\",\"content\"]}\n",
    )
    .unwrap();

    assert_ne!(app.task_output_content_max_scroll_by_id(tab_id), 100);
    let key_after = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("preview cache")
        .key
        .clone();
    assert_ne!(key_before, key_after);
    assert!(render_to_text(&mut app, 130, 18).contains("changed"));
}

#[test]
fn task_output_markdown_preview_cache_invalidates_when_width_changes() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "plan",
        "artifacts/plan.md",
        "# Plan\n\nA long markdown line that should wrap differently when the pane width changes.\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let wide_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("wide preview cache")
        .key
        .clone();

    render_to_text(&mut app, 70, 18);
    let narrow_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("narrow preview cache")
        .key
        .clone();

    assert_ne!(
        wide_key.markdown_options.max_width,
        narrow_key.markdown_options.max_width
    );
    assert_ne!(wide_key, narrow_key);
}

#[test]
fn task_output_plain_preview_cache_invalidates_when_width_changes() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.txt",
        "A long plain artifact line that wraps differently as the pane changes width.\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let wide_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("wide preview cache")
        .key
        .clone();

    render_to_text(&mut app, 70, 18);
    let narrow_key = app
        .task_artifact_preview_cache
        .get(&tab_id)
        .expect("narrow preview cache")
        .key
        .clone();

    assert_ne!(wide_key.preview_width, narrow_key.preview_width);
    assert_ne!(wide_key, narrow_key);
}

#[test]
fn task_output_plain_preview_sanitizes_terminal_controls() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.txt",
        "visible \x1b[1;40Htext^[[2K\x1b[?2004h\x07\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 130, 18);

    assert!(text.contains("visible text"), "{text}");
    assert!(!text.contains("40H"), "{text}");
    assert!(!text.contains("?2004h"), "{text}");
    assert!(!text.contains("2K"), "{text}");
    assert!(!text.contains('\x1b'), "{text}");
}

#[test]
fn task_output_row_cache_invalidates_when_prompt_or_log_changes() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    if let Some(MainTabKind::Task(tab)) = active_tab_kind_mut(&mut app) {
        tab.expanded_output_steps.insert("implement".to_owned());
    }

    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(!labels.iter().any(|label| label == "prompt.md"));
    assert!(!labels.iter().any(|label| label == "stdout.log"));

    store.write_prompt("implement", "implement prompt").unwrap();
    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(labels.iter().any(|label| label == "prompt.md"));

    let stdout = task_execution_file_path(store.root(), "implement", "stdout.log");
    fs::create_dir_all(stdout.parent().unwrap()).unwrap();
    fs::write(stdout, "implement stdout\n").unwrap();
    let labels = task_output_entry_labels(&app.task_output_state_for_tab(tab_id).unwrap().entries);
    assert!(labels.iter().any(|label| label == "transcript.md"));
    assert!(!labels.iter().any(|label| label == "stdout.log"));
}

#[test]
fn task_output_caches_clear_on_tab_close_and_force_remove() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.json",
        "{\"items\":[\"one\",\"two\"]}\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    assert!(app.task_output_entries_cache.contains_key(&tab_id));
    assert!(app.task_artifact_preview_cache.contains_key(&tab_id));

    app.close_active_tab();
    assert!(!app.task_output_entries_cache.contains_key(&tab_id));
    assert!(!app.task_artifact_preview_cache.contains_key(&tab_id));

    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let forced_tab_id = app.active_pane_tab_id().unwrap();
    assert!(app.task_output_entries_cache.contains_key(&forced_tab_id));
    assert!(app.task_artifact_preview_cache.contains_key(&forced_tab_id));

    app.force_remove_tab_by_id(forced_tab_id);
    assert!(!app.task_output_entries_cache.contains_key(&forced_tab_id));
    assert!(!app.task_artifact_preview_cache.contains_key(&forced_tab_id));
}

#[test]
fn task_output_browser_compact_mode_switches_between_list_and_content() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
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
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "# Narrow Artifact")
        .unwrap();
    let task_id = metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let buffer = render_to_buffer(&mut app, 90, 18);
    let text = buffer_to_text(&buffer);
    let tab_id = app.active_pane_tab_id().unwrap();
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("compact content area");
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    assert!(text.contains("Narrow Artifact"));
    assert!(
        app.layout
            .task_output_action_hits
            .iter()
            .all(|hit| hit.action != TaskOutputAction::OpenArtifactsFolder)
    );
    assert_eq!(
        copy.area.x.saturating_add(copy.area.width),
        preview_area
            .x
            .saturating_add(preview_area.width)
            .saturating_sub(1)
    );
    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &app_tx);

    let buffer = render_to_buffer(&mut app, 90, 18);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Artifacts"));
    assert!(text.contains("plan"));
    assert!(text.contains("plan.md"));
    assert!(!text.contains("artifacts/plan.md"));
    assert!(text.contains("Narrow Artifact"));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.output_focus == TaskOutputFocus::List
    ));

    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx);
    let text = render_to_text(&mut app, 90, 18);
    assert!(text.contains("Narrow Artifact"));
}

#[test]
fn active_task_transcript_follows_tail_until_user_scrolls_up() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    for index in 0..30 {
        app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
            task_key,
            event: crate::task_runner::TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::Stdout {
                    step_id: "plan".to_owned(),
                    chunk: format!("active line {index}\r\n"),
                },
            ),
        }));
    }
    let text = render_to_text(&mut app, 100, 30);

    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .terminal
            .screen()
            .contents()
            .contains("active line 29")
    );
    assert!(text.contains("active line 29"), "{text}");
    assert!(!text.contains("active line 0"), "{text}");
    assert_eq!(active_task_tab_follow_tail(&app), Some(true));
    app.handle_task_transcript_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(active_task_tab_follow_tail(&app), Some(false));
    assert!(active_task_tab_scroll(&app).is_some_and(|scroll| scroll > 0));
    app.handle_task_transcript_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    let text = render_to_text(&mut app, 100, 30);
    assert_eq!(active_task_tab_follow_tail(&app), Some(true));
    assert_eq!(active_task_tab_scroll(&app), Some(0));
    assert!(text.contains("active line 29"), "{text}");
    assert!(!text.contains("active line 0"), "{text}");
}

#[test]
fn active_task_tab_with_empty_terminal_renders_starting_placeholder() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    seed_active_task_tab(&mut app, "test");

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains(ACTIVE_TASK_STARTING_PLACEHOLDER));
}

#[test]
fn active_task_tab_with_control_only_terminal_renders_starting_placeholder() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
fn active_task_tab_with_visible_terminal_output_renders_terminal_content() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "visible stdout\r\n".to_owned(),
            },
        ),
    }));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stderr {
                step_id: "plan".to_owned(),
                chunk: "visible stderr\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("visible stdout"));
    assert!(text.contains("visible stderr"));
    assert!(!text.contains(ACTIVE_TASK_STARTING_PLACEHOLDER));
}

#[test]
fn active_task_output_keeps_live_transcript_selected_when_prompt_exists() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Running;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Running,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("plan", "plan prompt body").unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(&mut app) {
        tab.task_id = Some(task_id);
    }
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(store.root().to_path_buf());
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "live terminal output\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 120, 30);

    assert!(text.contains("prompt.md"), "{text}");
    assert!(text.contains("transcript.md"), "{text}");
    assert!(text.contains("live terminal output"), "{text}");
    assert!(!text.contains("plan prompt body"), "{text}");
}

#[test]
fn active_task_output_running_transcript_file_renders_artifact_not_live_stream() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    fs::write(
        store.transcript_artifact_path("plan"),
        "plan artifact transcript\n",
    )
    .unwrap();
    let mut app = test_app(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "plan".to_owned(),
                event: TranscriptEvent::agent("unrelated live semantic stream"),
            },
        ),
    }));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "unrelated live terminal\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 120, 30);
    let state = app.task_output_state_for_tab(tab_id).unwrap();

    assert!(text.contains("plan artifact transcript"), "{text}");
    assert!(!text.contains("unrelated live semantic stream"), "{text}");
    assert!(!text.contains("unrelated live terminal"), "{text}");
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { path, .. })
            if path == "artifacts/plan-transcript.md"
    ));
}

#[test]
fn active_task_output_scroll_pins_transcript_file_when_run_advances() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(
        &root,
        &[
            ("plan", StepStatus::Running),
            ("implement", StepStatus::Pending),
        ],
    );
    fs::write(
        store.transcript_artifact_path("plan"),
        "plan pinned transcript\n",
    )
    .unwrap();
    fs::write(
        store.transcript_artifact_path("implement"),
        "implement live transcript\n",
    )
    .unwrap();
    let mut app = test_app(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    render_to_text(&mut app, 120, 30);
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("artifact preview area");

    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        preview_area.x,
        preview_area.y,
    ));
    if let Some(run) = app.recent_tasks.first_mut() {
        run.metadata.steps[0].status = StepStatus::Completed;
        run.metadata.steps[1].status = StepStatus::Running;
    }
    let text = render_to_text(&mut app, 120, 30);

    assert!(text.contains("plan pinned transcript"), "{text}");
    assert!(!text.contains("implement live transcript"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab))
            if tab.output_selection_locked
                && tab.selected_output_key.is_some()
                && tab.expanded_output_steps.contains("plan")
    ));
}

#[test]
fn active_task_output_untouched_tab_follows_next_running_step() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(
        &root,
        &[
            ("plan", StepStatus::Running),
            ("implement", StepStatus::Pending),
        ],
    );
    fs::write(
        store.transcript_artifact_path("plan"),
        "plan default transcript\n",
    )
    .unwrap();
    fs::write(
        store.transcript_artifact_path("implement"),
        "implement followed transcript\n",
    )
    .unwrap();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("plan default transcript"), "{text}");

    if let Some(run) = app.recent_tasks.first_mut() {
        run.metadata.steps[0].status = StepStatus::Completed;
        run.metadata.steps[1].status = StepStatus::Running;
    }
    let text = render_to_text(&mut app, 120, 30);

    assert!(text.contains("implement followed transcript"), "{text}");
    assert!(!text.contains("plan default transcript"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab)) if !tab.output_selection_locked
    ));
}

#[test]
fn active_task_output_pinned_transcript_survives_row_insert_before_it() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    fs::write(
        store.transcript_artifact_path("plan"),
        "stable transcript body\n",
    )
    .unwrap();
    let mut app = test_app(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    render_to_text(&mut app, 120, 30);
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("artifact preview area");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        preview_area.x,
        preview_area.y,
    ));
    store
        .write_prompt("plan", "prompt inserted before transcript")
        .unwrap();
    let text = render_to_text(&mut app, 120, 30);
    let state = app.task_output_state_for_tab(tab_id).unwrap();

    assert!(text.contains("stable transcript body"), "{text}");
    assert!(
        !text.contains("prompt inserted before transcript"),
        "{text}"
    );
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { path, .. })
            if path == "artifacts/plan-transcript.md"
    ));
    assert!(state.selected_output > 1);
}

#[test]
fn active_task_output_mouse_selection_uses_rendered_default_tree() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Running;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/implement.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_prompt("implement", "selectable prompt body")
        .unwrap();
    fs::write(
        store.artifact_path("implement"),
        "{\"summary\":\"artifact\"}\n",
    )
    .unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(&mut app) {
        tab.task_id = Some(task_id);
    }
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(store.root().to_path_buf());
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("prompt.md"), "{text}");
    assert!(text.contains("output.json"), "{text}");
    let tab_id = app.active_pane_tab_id().unwrap();
    app.handle_task_output_key(tab_id, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("artifact"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab))
            if tab.expanded_output_steps.is_empty() && !tab.output_selection_locked
    ));

    let prompt = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        prompt.area.x,
        prompt.area.y,
    ));
    let text = render_to_text(&mut app, 120, 30);

    assert!(text.contains("selectable prompt body"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab))
            if tab.output_selection_locked
                && tab.selected_output == 1
                && tab.expanded_output_steps.contains("implement")
    ));
}

#[test]
fn active_task_chunks_before_render_are_parsed_on_next_render() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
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
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
fn pressing_enter_on_plan_approval_resumes_detached_in_background() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "plan",
        "Approve the generated plan?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    run.metadata.graph = Some(plan_approval_test_graph());
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan Checkpoint"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);

    assert!(!text.contains("Plan Checkpoint"));
    assert!(!active_tab_kind(&app).is_some_and(
        |kind| matches!(kind, MainTabKind::ActiveTask(tab) if tab.task_id == Some(run.metadata.id))
    ));
    let active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(run.metadata.id))
        .expect("resumed task is active");
    assert_eq!(active.phase, super::scheduler::ActiveTaskPhase::Queued);
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert!(app.active_tasks.values().any(|active| {
        active.task_id == Some(run.metadata.id)
            && active.phase == super::scheduler::ActiveTaskPhase::Queued
    }));
}

#[test]
fn continuing_active_review_checkpoint_replaces_waiting_active_task() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "review",
        "Approve the review?",
        UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    run.metadata.graph = Some(workflow_render_test_graph());
    write_review_artifact(
        &run,
        serde_json::json!({
            "verdict": "pass",
            "summary": "review passed",
            "findings": []
        }),
    );
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    app.refresh_tasks();

    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "checkpoint");
    if let Some(active) = app.active_tasks.get_mut(&task_key) {
        active.task_id = Some(run.metadata.id);
        active.task_dir = Some(run.task_dir.clone());
    }
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(&mut app) {
        tab.task_id = Some(run.metadata.id);
    }
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("✓ Review passed"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.error_message.is_none());
    assert!(!app.active_tasks.contains_key(&task_key));
    assert!(app.active_tasks.values().any(|active| {
        active.task_id == Some(run.metadata.id)
            && active.phase == super::scheduler::ActiveTaskPhase::Queued
    }));
}

#[test]
fn active_task_transcript_renders_cursor_redraws_as_terminal_screen() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "Thinking\rReady\x1b[K\nWarning\rDone\x1b[K\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("Ready"));
    assert!(text.contains("Done"));
    assert!(!text.contains("Task transcript"));
    assert!(!text.contains("Thinking"));
    assert!(!text.contains("Warning"));
    assert!(!text.contains("Wng"));
}

#[test]
fn saved_task_transcript_renders_cursor_redraws_as_terminal_screen() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(
        store.transcript_path(),
        "Thinking\rReady\x1b[K\nWarning\rDone\x1b[K\n",
    )
    .unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("Ready"));
    assert!(text.contains("Done"));
    assert!(text.contains("Transcript"));
    assert!(!text.contains("Thinking"));
    assert!(!text.contains("Warning"));
    assert!(!text.contains("Wng"));
}

#[test]
fn saved_task_transcript_replay_tails_oversized_transcript() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    mark_legacy_task_metadata(&mut metadata);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::write(
        store.transcript_path(),
        format!(
            "head-only marker\n{}\ntail-only marker\n",
            "x".repeat(FILE_SIZE_LIMIT as usize + 64)
        ),
    )
    .unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);

    let text = render_to_text(&mut app, 140, 24);

    assert!(text.contains("Earlier output omitted"), "{text}");
    assert!(text.contains("tail-only marker"), "{text}");
    assert!(!text.contains("head-only marker"), "{text}");
}

#[test]
fn active_task_transcript_resizes_parser_to_pane_content_area() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (resize_sender, resize_receiver) = watch::channel(HarnessTerminalSize::default());
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .terminal
        .set_resize_sender(Some(resize_sender));

    render_to_text(&mut app, 80, 16);
    let first_content = app
        .layout
        .pane_hits
        .iter()
        .find(|hit| hit.tab_id.is_some())
        .map(|hit| hit.content)
        .unwrap();
    let first_terminal_area = app
        .task_artifact_preview_area_for_tab(app.active_pane_tab_id().unwrap())
        .unwrap();
    let first_active = app.active_tasks.get(&task_key).unwrap();
    let first_terminal_size = first_active.terminal.size();
    assert_eq!(
        first_terminal_size,
        HarnessTerminalSize {
            rows: first_terminal_area.height.max(1),
            cols: first_terminal_area.width.max(1),
        }
    );
    assert_eq!(*resize_receiver.borrow(), first_terminal_size);
    assert_eq!(
        first_active.terminal.screen().size(),
        (first_terminal_size.rows, first_terminal_size.cols)
    );

    render_to_text(&mut app, 120, 26);
    let second_content = app
        .layout
        .pane_hits
        .iter()
        .find(|hit| hit.tab_id.is_some())
        .map(|hit| hit.content)
        .unwrap();
    let second_terminal_area = app
        .task_artifact_preview_area_for_tab(app.active_pane_tab_id().unwrap())
        .unwrap();
    let second_active = app.active_tasks.get(&task_key).unwrap();
    let second_terminal_size = second_active.terminal.size();

    assert_ne!(first_content, second_content);
    assert_eq!(
        second_terminal_size,
        HarnessTerminalSize {
            rows: second_terminal_area.height.max(1),
            cols: second_terminal_area.width.max(1),
        }
    );
    assert_eq!(*resize_receiver.borrow(), second_terminal_size);
    assert_eq!(
        second_active.terminal.screen().size(),
        (second_terminal_size.rows, second_terminal_size.cols)
    );
}

#[test]
fn scheduler_counts_running_slots_and_promotes_queued_fifo() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let older = queued_recent_task(&root, "older", OffsetDateTime::UNIX_EPOCH);
    let newer = queued_recent_task(
        &root,
        "newer",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    let running = queued_recent_task(
        &root,
        "running",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    app.recent_tasks = vec![newer.clone(), older.clone(), running.clone()];
    let newer_key = app.allocate_task_key();
    let older_key = app.allocate_task_key();
    let running_key = app.allocate_task_key();
    app.active_tasks.insert(
        newer_key,
        ActiveTask::queued(
            newer.metadata.id,
            newer.task_dir.clone(),
            newer.metadata.workflow_id.clone(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );
    app.active_tasks.insert(
        older_key,
        ActiveTask::queued(
            older.metadata.id,
            older.task_dir.clone(),
            older.metadata.workflow_id.clone(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );
    let mut active_running = ActiveTask::queued(
        running.metadata.id,
        running.task_dir.clone(),
        running.metadata.workflow_id.clone(),
        None,
        None,
        HarnessTerminalSize::default(),
        true,
    );
    active_running.phase = super::scheduler::ActiveTaskPhase::Running;
    app.active_tasks.insert(running_key, active_running);

    assert_eq!(app.active_task_slot_count(), 1);
    assert_eq!(app.next_queued_task_key(), Some(older_key));
}

#[test]
fn scheduler_dependency_waiting_tasks_do_not_consume_slots_or_block_later_tasks() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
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
    waiting.metadata.serial = true;
    waiting.metadata.depends_on = vec![dependency.metadata.id];
    write_json(task_metadata_path(&waiting.task_dir), &waiting.metadata).unwrap();
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    app.recent_tasks = vec![normal.clone(), waiting.clone(), dependency.clone()];
    let waiting_key = insert_scheduler_task(
        &mut app,
        &waiting,
        super::scheduler::ActiveTaskPhase::Queued,
    );
    let normal_key =
        insert_scheduler_task(&mut app, &normal, super::scheduler::ActiveTaskPhase::Queued);

    assert_eq!(app.active_task_slot_count(), 0);
    assert_eq!(app.next_queued_task_key(), Some(normal_key));
    assert_eq!(
        app.active_tasks[&waiting_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_starts_mutating_task_while_another_mutating_task_runs() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 2;
    let running = queued_mutating_recent_task(
        &root,
        "running",
        OffsetDateTime::UNIX_EPOCH,
        "change parser",
        "# Plan\nUpdate src/lib.rs",
    );
    let candidate = queued_mutating_recent_task(
        &root,
        "candidate",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        "change same parser",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    app.recent_tasks = vec![candidate.clone(), running.clone()];
    insert_scheduler_task(
        &mut app,
        &running,
        super::scheduler::ActiveTaskPhase::Running,
    );
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
    let metadata = ArtifactStore::open(&root, candidate.metadata.id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert!(metadata.depends_on.is_empty());
    assert!(metadata.labels.is_empty());
    assert!(!candidate.task_dir.join("history").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_limit_risk_prompts_before_start_and_continue_starts() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 1;
    let now = OffsetDateTime::now_utc();
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "risk-workflow",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "risk-workflow",
        now,
        "risky start",
        "# Plan\nUpdate src/lib.rs",
    );
    let manifest = super::scheduler::TuiLaunchManifest::start_workflow(
        candidate.metadata.workflow_id.clone(),
        candidate.metadata.input.clone().unwrap(),
        1,
        TaskOptions::default(),
    );
    super::scheduler::write_tui_launch_manifest(&candidate.task_dir, &manifest).unwrap();
    app.harness_limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    app.recent_tasks = history;
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
    let (message, action) = app.confirmation.take().expect("limit risk confirmation");
    assert!(
        message.contains("may exhaust the Codex 5h limit"),
        "{message}"
    );
    assert_eq!(
        app.active_tasks[&candidate_key]
            .pending_limit_risk_confirmation
            .as_deref(),
        Some(message.as_str())
    );
    assert!(matches!(
        action,
        ConfirmAction::ContinueLimitRisk { task_key } if task_key == candidate_key
    ));

    assert!(!app.execute_confirmed(action, &app_tx, &log_tx).unwrap());

    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
    assert!(app.active_tasks[&candidate_key].limit_risk_accepted);
    assert!(
        app.active_tasks[&candidate_key]
            .pending_limit_risk_confirmation
            .is_none()
    );
}

#[test]
fn scheduler_limit_risk_repeated_passes_keep_first_prompt() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 1;
    let now = OffsetDateTime::now_utc();
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "stable-risk",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "stable-risk",
        now,
        "stable risky start",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    app.harness_limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    app.recent_tasks = history;
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    let first_message = app
        .confirmation
        .as_ref()
        .map(|(message, _)| message.clone())
        .expect("limit risk confirmation");
    app.harness_limits = vec![codex_available_limit_entry(
        99.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.confirmation.as_ref().map(|(message, _)| message),
        Some(&first_message)
    );
    assert_eq!(
        app.active_tasks[&candidate_key]
            .pending_limit_risk_confirmation
            .as_deref(),
        Some(first_message.as_str())
    );

    app.confirmation = Some((
        "Other confirmation?".to_owned(),
        ConfirmAction::AbortAllTasks,
    ));
    app.try_start_queued_tasks(&app_tx);
    assert_eq!(
        app.confirmation
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("Other confirmation?")
    );

    app.handle_confirmation_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.confirmation.as_ref().map(|(message, _)| message),
        Some(&first_message)
    );
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::ContinueLimitRisk { task_key }) if *task_key == candidate_key
    ));
}

#[test]
fn scheduler_limit_risk_cancel_stops_queued_run() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let now = OffsetDateTime::now_utc();
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "cancel-risk",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "cancel-risk",
        now,
        "cancel risky start",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    app.harness_limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    app.recent_tasks = history;
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::ContinueLimitRisk { task_key }) if *task_key == candidate_key
    ));
    assert!(
        app.active_tasks[&candidate_key]
            .pending_limit_risk_confirmation
            .is_some()
    );

    app.handle_confirmation_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(!app.active_tasks.contains_key(&candidate_key));
    let metadata = ArtifactStore::open(&root, candidate.metadata.id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
}

#[test]
fn scheduler_limit_risk_pending_confirmation_blocks_later_queued_tasks() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 2;
    let now = OffsetDateTime::now_utc();
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "fifo-risk",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "fifo-risk",
        now,
        "fifo risky start",
        "# Plan\nUpdate src/lib.rs",
    );
    let later = queued_mutating_recent_task(
        &root,
        "safe-later",
        now + time::Duration::seconds(1),
        "safe later start",
        "# Plan\nUpdate src/other.rs",
    );
    write_resume_manifest(&candidate);
    write_resume_manifest(&later);
    app.harness_limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    app.recent_tasks = history;
    app.recent_tasks.push(later.clone());
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::scheduler::ActiveTaskPhase::Queued,
    );
    let later_key =
        insert_scheduler_task(&mut app, &later, super::scheduler::ActiveTaskPhase::Queued);

    app.try_start_queued_tasks(&app_tx);
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(app.active_task_slot_count(), 0);
    assert_eq!(app.next_queued_task_key(), Some(candidate_key));
    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&later_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn scheduler_limit_risk_waiting_state_renders_in_ui() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 1;
    let now = OffsetDateTime::now_utc();
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "render-risk",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "render-risk",
        now,
        "render risky start",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    app.harness_limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    app.recent_tasks = history;
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    let expected_status = format!(
        "task {} waiting for limit confirmation",
        candidate.metadata.id
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some(expected_status.as_str())
    );
    app.confirmation = None;
    app.open_or_focus_active_task_output(candidate_key);
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("Task is waiting for limit confirmation."),
        "{text}"
    );
    app.activate_tab_by_index(0);
    let dashboard_text = render_to_text(&mut app, 120, 30);
    assert!(
        dashboard_text.contains("WAITING FOR LIMIT CONFIRMATION"),
        "{dashboard_text}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_missing_cached_limits_do_not_block_start() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 1;
    let now = OffsetDateTime::now_utc();
    let candidate = queued_mutating_recent_task(
        &root,
        "no-limit-cache",
        now,
        "safe start",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    app.recent_tasks = vec![candidate.clone()];
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert!(app.confirmation.is_none());
    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
}

#[test]
fn scheduler_restores_dependency_waiting_tasks() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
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
    app.recent_tasks = vec![waiting.clone(), dependency];

    app.restore_queued_tasks(&app_tx);

    assert!(app.active_tasks.values().any(|active| {
        active.task_id == Some(waiting.metadata.id)
            && active.phase == super::scheduler::ActiveTaskPhase::Queued
    }));
}

#[test]
fn scheduler_restore_ignores_stopped_run_with_stale_launch_manifest() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let mut run = queued_recent_task(&root, "stopped", OffsetDateTime::UNIX_EPOCH);
    run.metadata.status = TaskStatus::Stopped;
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    write_resume_manifest(&run);
    app.recent_tasks = vec![run.clone()];

    app.restore_queued_tasks(&app_tx);

    assert!(app.active_tasks.is_empty());
    assert!(app.status_message.is_none());
}

#[test]
fn scheduler_restore_ignores_automation_run_with_launch_manifest() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let mut run = queued_recent_task(&root, "automation", OffsetDateTime::UNIX_EPOCH);
    run.metadata.automation_source = Some(crate::artifacts::AutomationTaskSource {
        rule_id: "nightly".to_owned(),
        trigger_kind: crate::artifacts::AutomationTriggerKind::Schedule,
        fire_key: "schedule:nightly:test".to_owned(),
        fired_at: OffsetDateTime::UNIX_EPOCH,
        tracker_issue: None,
        github_issue: None,
    });
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    write_resume_manifest(&run);
    app.recent_tasks = vec![run.clone()];

    app.restore_queued_tasks(&app_tx);

    assert!(app.active_tasks.is_empty());
    assert!(app.status_message.is_none());
}

#[test]
fn scheduler_restore_keeps_only_automatic_audit_queue_now_tasks_detached() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    let summary_task_id = uuid::Uuid::new_v4();

    let mut automatic =
        queued_recent_task(&root, "plan_implement_review", OffsetDateTime::UNIX_EPOCH);
    automatic.metadata.input = Some(WorkflowInput {
        user_prompt: "automatic audit fix".to_owned(),
        target: root.clone(),
        input: Some(json!({
            "audit_codebase_fix": {
                "summary_task_id": summary_task_id.to_string(),
                "finding_index": 0,
                "automatic_queue_now": true,
            }
        })),
        image_attachments: Vec::new(),
    });
    write_json(task_metadata_path(&automatic.task_dir), &automatic.metadata).unwrap();
    write_resume_manifest(&automatic);

    let mut manual = queued_recent_task(
        &root,
        "plan_implement_review",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    manual.metadata.input = Some(WorkflowInput {
        user_prompt: "manual audit fix".to_owned(),
        target: root.clone(),
        input: Some(json!({
            "audit_codebase_fix": {
                "summary_task_id": summary_task_id.to_string(),
                "finding_index": 1,
            }
        })),
        image_attachments: Vec::new(),
    });
    write_json(task_metadata_path(&manual.task_dir), &manual.metadata).unwrap();
    write_resume_manifest(&manual);
    app.recent_tasks = vec![manual.clone(), automatic.clone()];

    app.restore_queued_tasks(&app_tx);

    let automatic_active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(automatic.metadata.id))
        .expect("automatic audit fix restored");
    assert!(automatic_active.tab_id.is_none());
    assert!(automatic_active.detached);
    let manual_active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(manual.metadata.id))
        .expect("manual audit fix restored");
    assert!(manual_active.tab_id.is_none());
    assert!(manual_active.detached);
}

#[test]
fn scheduler_serial_waits_behind_running_run_and_blocks_later_normal_tasks() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let running = queued_recent_task(&root, "running", OffsetDateTime::UNIX_EPOCH);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    app.recent_tasks = vec![normal.clone(), serial.clone(), running.clone()];
    insert_scheduler_task(
        &mut app,
        &running,
        super::scheduler::ActiveTaskPhase::Running,
    );
    let serial_key =
        insert_scheduler_task(&mut app, &serial, super::scheduler::ActiveTaskPhase::Queued);
    let normal_key =
        insert_scheduler_task(&mut app, &normal, super::scheduler::ActiveTaskPhase::Queued);

    assert_eq!(app.next_queued_task_key(), Some(serial_key));
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_starts_serial_only_when_no_run_is_active() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let serial = queued_recent_task_with_serial(&root, "serial", OffsetDateTime::UNIX_EPOCH, true);
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    write_resume_manifest(&serial);
    app.recent_tasks = vec![normal.clone(), serial.clone()];
    let serial_key =
        insert_scheduler_task(&mut app, &serial, super::scheduler::ActiveTaskPhase::Queued);
    let normal_key =
        insert_scheduler_task(&mut app, &normal, super::scheduler::ActiveTaskPhase::Queued);

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn scheduler_normal_tasks_do_not_start_while_serial_run_is_active() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let serial = queued_recent_task_with_serial(&root, "serial", OffsetDateTime::UNIX_EPOCH, true);
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    app.recent_tasks = vec![normal.clone(), serial.clone()];
    insert_scheduler_task(
        &mut app,
        &serial,
        super::scheduler::ActiveTaskPhase::Running,
    );
    let normal_key =
        insert_scheduler_task(&mut app, &normal, super::scheduler::ActiveTaskPhase::Queued);

    assert!(app.has_running_serial_run());
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_multiple_serial_tasks_execute_one_at_a_time() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let first = queued_recent_task_with_serial(&root, "first", OffsetDateTime::UNIX_EPOCH, true);
    let second = queued_recent_task_with_serial(
        &root,
        "second",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    write_resume_manifest(&first);
    app.recent_tasks = vec![second.clone(), first.clone()];
    let first_key =
        insert_scheduler_task(&mut app, &first, super::scheduler::ActiveTaskPhase::Queued);
    let second_key =
        insert_scheduler_task(&mut app, &second, super::scheduler::ActiveTaskPhase::Queued);

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&first_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
    assert_eq!(
        app.active_tasks[&second_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn scheduler_persists_serial_predecessors_when_enqueuing_serial_run() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let earlier = queued_recent_task(&root, "earlier", OffsetDateTime::UNIX_EPOCH);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    app.recent_tasks = vec![earlier.clone()];
    insert_scheduler_task(
        &mut app,
        &earlier,
        super::scheduler::ActiveTaskPhase::Running,
    );

    let outcome = crate::task_runner::TaskOutcome {
        task_id: serial.metadata.id,
        status: serial.metadata.status,
        task_dir: serial.task_dir.clone(),
    };
    let manifest = super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::serial());

    app.enqueue_prepared_task_pending(
        outcome,
        serial.metadata.workflow_id.clone(),
        None,
        None,
        false,
        true,
        &manifest,
    )
    .unwrap();

    let manifest = super::scheduler::read_tui_launch_manifest(&serial.task_dir).unwrap();
    assert_eq!(manifest.serial_predecessors(), [earlier.metadata.id]);
}

#[test]
fn scheduler_nonserial_launch_manifest_omits_serial_predecessors() {
    let AppFixture { workspace, mut app } = AppFixture::new();
    let root = workspace.root.clone();
    let earlier = queued_recent_task(&root, "earlier", OffsetDateTime::UNIX_EPOCH);
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    app.recent_tasks = vec![earlier.clone()];
    insert_scheduler_task(
        &mut app,
        &earlier,
        super::scheduler::ActiveTaskPhase::Running,
    );

    let outcome = crate::task_runner::TaskOutcome {
        task_id: normal.metadata.id,
        status: normal.metadata.status,
        task_dir: normal.task_dir.clone(),
    };
    let manifest = super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());

    app.enqueue_prepared_task_pending(
        outcome,
        normal.metadata.workflow_id.clone(),
        None,
        None,
        false,
        true,
        &manifest,
    )
    .unwrap();

    let manifest_value: serde_json::Value =
        read_json(super::scheduler::tui_launch_manifest_path(&normal.task_dir)).unwrap();
    assert!(manifest_value.get("serial_predecessors").is_none());
}

#[test]
fn scheduler_serial_waits_for_completed_predecessor_pending_apply_and_blocks_later_runs() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let predecessor = completed_mutating_recent_task_with_final_patch(
        &root,
        "predecessor",
        OffsetDateTime::UNIX_EPOCH,
    );
    write_task_delivery_queue_item(&root, predecessor.metadata.id, QueueItemStatus::Pending);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    write_resume_manifest_with_serial_predecessors(&serial, [predecessor.metadata.id]);
    app.recent_tasks = vec![normal.clone(), serial.clone(), predecessor.clone()];
    let serial_key = insert_scheduler_task_with_serial_predecessors(
        &mut app,
        &serial,
        super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );
    let normal_key =
        insert_scheduler_task(&mut app, &normal, super::scheduler::ActiveTaskPhase::Queued);

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_starts_after_predecessor_apply_queue_succeeds() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let predecessor = completed_mutating_recent_task_with_final_patch(
        &root,
        "predecessor",
        OffsetDateTime::UNIX_EPOCH,
    );
    let mut predecessor = predecessor;
    mark_recent_task_committed(&mut predecessor);
    write_task_delivery_queue_item(&root, predecessor.metadata.id, QueueItemStatus::Succeeded);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    write_resume_manifest_with_serial_predecessors(&serial, [predecessor.metadata.id]);
    app.recent_tasks = vec![serial.clone(), predecessor.clone()];
    let serial_key = insert_scheduler_task_with_serial_predecessors(
        &mut app,
        &serial,
        super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
}

#[test]
fn scheduler_serial_apply_problem_stays_queued_and_blocks_later_runs() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let predecessor = completed_mutating_recent_task_with_final_patch(
        &root,
        "predecessor",
        OffsetDateTime::UNIX_EPOCH,
    );
    write_task_delivery_queue_item(&root, predecessor.metadata.id, QueueItemStatus::Conflict);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    write_resume_manifest_with_serial_predecessors(&serial, [predecessor.metadata.id]);
    app.recent_tasks = vec![normal.clone(), serial.clone(), predecessor.clone()];
    let serial_key = insert_scheduler_task_with_serial_predecessors(
        &mut app,
        &serial,
        super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );
    let normal_key =
        insert_scheduler_task(&mut app, &normal, super::scheduler::ActiveTaskPhase::Queued);

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
    let metadata: TaskMetadata = read_json(task_metadata_path(&serial.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_starts_after_predecessor_reaches_applied() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let mut predecessor = completed_mutating_recent_task_with_final_patch(
        &root,
        "predecessor",
        OffsetDateTime::UNIX_EPOCH,
    );
    set_recent_task_status(&mut predecessor, TaskStatus::Completed);
    mark_recent_task_committed(&mut predecessor);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    write_resume_manifest_with_serial_predecessors(&serial, [predecessor.metadata.id]);
    app.recent_tasks = vec![serial.clone(), predecessor.clone()];
    let serial_key = insert_scheduler_task_with_serial_predecessors(
        &mut app,
        &serial,
        super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_does_not_wait_for_completed_noop_predecessor() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let predecessor =
        completed_readonly_recent_task(&root, "predecessor", OffsetDateTime::UNIX_EPOCH);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    write_resume_manifest_with_serial_predecessors(&serial, [predecessor.metadata.id]);
    app.recent_tasks = vec![serial.clone(), predecessor.clone()];
    let serial_key = insert_scheduler_task_with_serial_predecessors(
        &mut app,
        &serial,
        super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_waits_through_queue_rework_until_predecessor_applies() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    app.max_active_tasks = 3;
    let mut predecessor = completed_mutating_recent_task_with_final_patch(
        &root,
        "predecessor",
        OffsetDateTime::UNIX_EPOCH,
    );
    write_task_delivery_queue_item(&root, predecessor.metadata.id, QueueItemStatus::Reworked);
    let serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    write_resume_manifest_with_serial_predecessors(&serial, [predecessor.metadata.id]);
    app.recent_tasks = vec![serial.clone(), predecessor.clone()];
    let serial_key = insert_scheduler_task_with_serial_predecessors(
        &mut app,
        &serial,
        super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );

    set_recent_task_status(&mut predecessor, TaskStatus::Queued);
    write_resume_manifest(&predecessor);
    app.recent_tasks = vec![serial.clone(), predecessor.clone()];
    let predecessor_key = insert_scheduler_task(
        &mut app,
        &predecessor,
        super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&predecessor_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );

    app.active_tasks.remove(&predecessor_key);
    set_recent_task_status(&mut predecessor, TaskStatus::Completed);
    mark_recent_task_committed(&mut predecessor);
    app.recent_tasks = vec![serial.clone(), predecessor];

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
}

#[test]
fn scheduler_restores_serial_predecessors_from_launch_manifest() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let predecessor = completed_mutating_recent_task_with_final_patch(
        &root,
        "predecessor",
        OffsetDateTime::UNIX_EPOCH,
    );
    write_task_delivery_queue_item(&root, predecessor.metadata.id, QueueItemStatus::Pending);
    let mut serial = queued_recent_task_with_serial(
        &root,
        "serial",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
        true,
    );
    serial.metadata.status = TaskStatus::Queued;
    write_json(task_metadata_path(&serial.task_dir), &serial.metadata).unwrap();
    write_resume_manifest_with_serial_predecessors(&serial, [predecessor.metadata.id]);
    app.recent_tasks = vec![serial.clone(), predecessor.clone()];

    app.restore_queued_tasks(&app_tx);

    let active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(serial.metadata.id))
        .expect("restored serial active task");
    assert_eq!(active.serial_predecessors, [predecessor.metadata.id]);
    assert_eq!(active.phase, super::scheduler::ActiveTaskPhase::Queued);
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
        super::scheduler::task_base_from_task_dir(&run.task_dir, run.metadata.id).unwrap(),
        target_root
    );
    app.stop_queued_run(task_key).unwrap();

    let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert!(!app.active_tasks.contains_key(&task_key));
}

#[tokio::test]
async fn queued_launch_error_stops_queued_run_and_removes_manifest() {
    let (_temp, root) = temp_root();
    let run = queued_recent_task(&root, "workflow", OffsetDateTime::UNIX_EPOCH);
    let manifest = super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::scheduler::write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();

    let result = super::scheduler::execute_tui_launch_manifest(
        root.clone(),
        run.metadata.id,
        manifest,
        TaskControl::default(),
    )
    .await;

    assert!(result.is_err());
    let metadata: TaskMetadata = read_json(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
    assert!(!super::scheduler::tui_launch_manifest_path(&run.task_dir).exists());
}

#[test]
fn legacy_auto_open_output_config_loads_without_warning() {
    let (_temp, root) = temp_root();
    write_tui_config(&root, r#"{"tasks":{"auto_open_output":"no"}}"#);

    let (config, warning) = load_tui_config(&root);

    assert_eq!(config, TuiConfig::default());
    assert!(warning.is_none());
}

#[test]
fn refresh_queue_defers_codex_trust_warning_scrub_while_queue_worker_active() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "plan": "danger"
            }
        }"#,
    );
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let warning = crate::codex_trust::evaluate_codex_trust(&root, &config)
        .unwrap()
        .role_warning(HarnessRole::WorkflowPlan)
        .unwrap();
    crate::codex_trust::trust_codex_profile(&root, &config, "danger").unwrap();
    let store = QueueStore::new(root.clone());
    let mut item = test_queue_item("apply");
    item.status = QueueItemStatus::Succeeded;
    item.phase = QueuePhase::Completed;
    item.warnings = vec![warning.clone()];
    let item_id = item.id;
    store.write_item(&item).unwrap();
    let mut app = test_app(root.clone());

    app.queue_worker_active = true;
    app.refresh_queue();

    assert_eq!(
        store.read_item(item_id).unwrap().warnings,
        std::slice::from_ref(&warning)
    );
    assert_eq!(app.queue_items[0].warnings, std::slice::from_ref(&warning));

    app.queue_worker_active = false;
    app.refresh_queue();

    assert!(store.read_item(item_id).unwrap().warnings.is_empty());
    assert!(app.queue_items[0].warnings.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_preserves_serial_for_each_batch_order_before_later_normal_tasks() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx,
    } = ChannelAppFixture::git();
    let root = workspace.root.clone();
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt =
        "/for-each --items [first,second] --do 'Run {{item}}' --serial".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let input = WorkflowInput {
        user_prompt: "normal run".to_owned(),
        target: root,
        input: None,
        image_attachments: Vec::new(),
    };
    app.launch_start_run(
        "ask".to_owned(),
        input,
        None,
        TaskOptions::default(),
        &app_tx,
        &log_tx,
    );

    let task_keys = app.active_tasks.keys().copied().collect::<Vec<_>>();
    assert_eq!(task_keys.len(), 3);
    for task_key in &task_keys {
        rewrite_active_task_created_at(&app, *task_key, OffsetDateTime::UNIX_EPOCH);
    }
    app.refresh_tasks();
    app.max_active_tasks = 2;

    assert_eq!(app.next_queued_task_key(), Some(task_keys[0]));
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&task_keys[0]].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
    assert_eq!(
        app.active_tasks[&task_keys[1]].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&task_keys[2]].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );

    app.try_start_queued_tasks(&app_tx);
    assert_eq!(
        app.active_tasks[&task_keys[2]].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );

    let mut first_metadata = read_active_task_metadata(&app.active_tasks[&task_keys[0]]);
    ArtifactStore::open(&first_metadata.target, first_metadata.id)
        .unwrap()
        .set_task_status(&mut first_metadata, TaskStatus::Completed)
        .unwrap();
    app.active_tasks.remove(&task_keys[0]);
    app.refresh_tasks();
    assert_eq!(app.next_queued_task_key(), Some(task_keys[1]));
    app.try_start_queued_tasks(&app_tx);
    assert_eq!(
        app.active_tasks[&task_keys[1]].phase,
        super::scheduler::ActiveTaskPhase::Running
    );
    assert_eq!(
        app.active_tasks[&task_keys[2]].phase,
        super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn queue_finished_with_blocker_does_not_report_drained() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::new();
    let item_id = uuid::Uuid::new_v4();

    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(QueueDrainReport {
            processed: 0,
            blocked: Some(QueueBlockedItem {
                id: item_id,
                title: "remote sync".to_owned(),
                status: QueueItemStatus::Conflict,
                phase: QueuePhase::Rebase,
                error: Some("remote rebase conflicted".to_owned()),
            }),
            busy: None,
            reworked_task_ids: Vec::new(),
        }),
    });

    assert_eq!(app.status_message.as_deref(), Some("queue blocked"));
    assert_ne!(app.status_message.as_deref(), Some("queue drained"));
    let warning = app.queue_warning.as_deref().unwrap();
    assert!(warning.contains(&item_id.to_string()[..8]));
    assert!(warning.contains("remote sync failed during rebase"));
    assert!(warning.contains("remote rebase conflicted"));
}

#[test]
fn queue_finished_with_busy_lock_does_not_report_drained_or_warning() {
    let AppFixture {
        workspace: _workspace,
        mut app,
    } = AppFixture::git();

    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(QueueDrainReport {
            processed: 0,
            blocked: None,
            busy: Some(QueueDrainBusy {
                lock_path: Utf8PathBuf::from(".forgra/queue/drain.lock"),
                pid: Some(123),
                started_at: None,
                age: Some("1s".to_owned()),
                diagnostic: "pid 123, age 1s".to_owned(),
            }),
            reworked_task_ids: Vec::new(),
        }),
    });

    assert_eq!(
        app.status_message.as_deref(),
        Some("queue already running: pid 123, age 1s")
    );
    assert_ne!(app.status_message.as_deref(), Some("queue drained"));
    assert!(app.queue_warning.is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn queue_finished_reworked_tasks_enqueue_resume_and_start_when_slots_available() {
    let ChannelAppFixture {
        workspace,
        mut app,
        app_tx,
        log_tx: _,
    } = ChannelAppFixture::new();
    let root = workspace.root.clone();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "workflow", TaskStatus::Queued);
    app.max_active_tasks = 1;

    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(QueueDrainReport {
            processed: 1,
            blocked: None,
            busy: None,
            reworked_task_ids: vec![task_id],
        }),
    });

    assert_eq!(
        app.status_message.as_deref(),
        Some("queue reworked 1 task(s)")
    );
    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(task_id));
    assert_eq!(active.phase, super::scheduler::ActiveTaskPhase::Queued);
    assert!(super::scheduler::tui_launch_manifest_path(active.task_dir.as_ref().unwrap()).exists());

    app.try_start_queued_tasks(&app_tx);

    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.phase, super::scheduler::ActiveTaskPhase::Running);
}

#[test]
fn refresh_queue_surfaces_existing_blocker() {
    let AppFixture { workspace, mut app } = AppFixture::git();
    let root = workspace.root.clone();
    let store = QueueStore::new(root);
    let mut item = test_queue_item("sync");
    item.kind = QueueItemKind::RemoteSync {
        reason: "before apply".to_owned(),
        allow_dirty: false,
    };
    item.status = QueueItemStatus::Conflict;
    item.phase = QueuePhase::Rebase;
    item.error = Some("remote rebase conflicted".to_owned());
    store.write_item(&item).unwrap();

    app.refresh_queue();

    assert!(app.queue_warning.as_deref().is_some_and(|warning| {
        warning.contains("Queue blocked")
            && warning.contains("remote sync failed during rebase")
            && warning.contains("remote rebase conflicted")
    }));
}

#[test]
fn applying_run_behind_blocked_sync_surfaces_queue_warning() {
    let (_temp, root) = temp_git_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "blocked-apply", TaskStatus::Completed);
    fs::create_dir_all(task_root(&root, task_id).join("patches")).unwrap();
    fs::write(
        task_root(&root, task_id)
            .join("patches")
            .join("final.patch"),
        "diff --git a/file b/file\n",
    )
    .unwrap();
    let store = QueueStore::new(root.clone());
    let mut blocker = test_queue_item("sync");
    blocker.kind = QueueItemKind::RemoteSync {
        reason: "before previous apply".to_owned(),
        allow_dirty: false,
    };
    blocker.status = QueueItemStatus::Conflict;
    blocker.phase = QueuePhase::Rebase;
    blocker.error = Some("remote rebase conflicted".to_owned());
    store.write_item(&blocker).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let should_quit = app
        .execute_confirmed(ConfirmAction::ApplyFinal { task_id }, &app_tx, &log_tx)
        .unwrap();

    assert!(!should_quit);
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
    assert!(app.queue_warning.as_deref().is_some_and(|warning| {
        warning.contains("Queue blocked") && warning.contains("remote rebase conflicted")
    }));
}

#[test]
fn pending_task_delivery_queue_items_schedule_dashboard_animation_redraws() {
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
    assert!(app.next_animation_redraw_at(now).is_some());
}

#[test]
fn active_queue_worker_schedules_dashboard_animation_redraws() {
    let (_temp, root) = temp_root();
    let run = dashboard_recent_task(&root, "running delivery redraw", TaskStatus::Completed);
    let task_id = run.metadata.id;
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    app.recent_tasks = vec![run];
    let now = Instant::now();

    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Running);
    app.refresh_queue_lightweight();

    assert!(app.active_tasks.is_empty());
    assert_eq!(app.next_animation_redraw_at(now), None);

    app.queue_worker_active = true;

    assert!(app.next_animation_redraw_at(now).is_some());
}
