use super::*;

#[test]
fn dashboard_serial_blocked_active_task_appears_under_queued() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let running = dashboard_recent_task(&root, "already running", TaskStatus::Running);
    let mut serial = dashboard_recent_task(&root, "serial wait", TaskStatus::Running);
    serial.metadata.serial = true;
    app.recent_tasks = vec![running.clone(), serial.clone()];
    let running_key = insert_scheduler_task(
        &mut app,
        &running,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    let serial_key = insert_scheduler_task(
        &mut app,
        &serial,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    let buffer = render_to_buffer(&mut app, 180, 42);
    let queued_heading = text_position(&buffer, "Queued").expect("queued heading");
    let active_heading = text_position(&buffer, "Active").expect("active heading");
    let serial_card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if *key == serial_key
        )
    });
    let running_card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if *key == running_key
        )
    });

    assert!(queued_heading.1 < serial_card.area.y);
    assert!(serial_card.area.y < active_heading.1);
    assert!(active_heading.1 < running_card.area.y);
}

#[tokio::test(flavor = "current_thread")]
async fn checkout_gate_projection_and_scheduler_only_wait_for_prerequisite_owner() {
    use crate::checkout_gate as gate;
    let (_temp, root) = temp_git_root();
    let owner = queued_recent_task(&root, "owner", OffsetDateTime::UNIX_EPOCH);
    gate::register(&root, &owner.metadata).unwrap();
    let unrelated = queued_recent_task(
        &root,
        "unrelated",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    write_resume_manifest(&unrelated);
    let mut dependent = queued_recent_task(
        &root,
        "dependent",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    dependent.metadata.depends_on = vec![owner.metadata.id];
    write_resume_manifest(&dependent);

    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 2;
    app.recent_tasks = vec![unrelated.clone(), dependent.clone(), owner.clone()];
    super::super::project_fixture_tasks(&mut app);

    assert!(
        app.dashboard_task_projections
            .get(&unrelated.metadata.id)
            .unwrap()
            .git_wait
            .is_none()
    );
    let wait = app
        .dashboard_task_projections
        .get(&dependent.metadata.id)
        .unwrap()
        .git_wait
        .as_deref()
        .expect("direct prerequisite owner wait");
    assert!(wait.contains(&owner.metadata.id.to_string()), "{wait}");
    assert!(!wait.contains(&unrelated.metadata.id.to_string()), "{wait}");

    app.try_start_queued_tasks(&app_tx);

    let unrelated_active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(unrelated.metadata.id))
        .expect("unrelated queued task starts");
    assert_admission_pending(unrelated_active);
    assert!(
        !app.active_tasks
            .values()
            .any(|active| active.task_id == Some(dependent.metadata.id))
    );
    assert!(gate::owns(&root, &owner.metadata).unwrap());
}

#[test]
fn dashboard_dependency_waiting_task_appears_under_queued() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let waiting =
        dashboard_recent_task(&root, "dependency wait", TaskStatus::WaitingForDependencies);
    let waiting_id = waiting.metadata.id;
    app.recent_tasks = vec![waiting];

    let buffer = render_to_buffer(&mut app, 180, 34);
    let text = buffer_to_text(&buffer);
    let queued_heading = text_position(&buffer, "Queued").expect("queued heading");
    let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == waiting_id
        )
    });

    assert!(queued_heading.1 < card.area.y);
    assert!(!text.contains("Active"));
}

#[test]
fn dashboard_and_archived_task_cards_hide_serial_prefix_for_done_statuses() {
    let (_temp, root) = temp_root();
    let mut dashboard_task =
        dashboard_recent_task(&root, "serial dashboard", TaskStatus::Completed);
    dashboard_task.metadata.serial = true;
    let mut applied_run = dashboard_recent_task(&root, "serial applied", TaskStatus::Completed);
    applied_run.metadata.serial = true;
    mark_recent_task_committed(&mut applied_run);
    let mut running_run = dashboard_recent_task(&root, "serial running", TaskStatus::Running);
    running_run.metadata.serial = true;
    let mut dashboard_app = test_app(root.clone());
    dashboard_app.dashboard_max_age_hours = 0;
    dashboard_app.dashboard_max_age_hours_config = Some(0);
    dashboard_app.recent_tasks = vec![dashboard_task, applied_run, running_run];

    let dashboard_text = render_to_text(&mut dashboard_app, 220, 38);

    assert!(dashboard_text.contains("COMPLETED"));
    assert!(dashboard_text.contains("COMMITTED"));
    assert!(dashboard_text.contains("SERIAL RUNNING"));
    assert!(!dashboard_text.contains("SERIAL COMPLETED"));
    assert!(!dashboard_text.contains("SERIAL COMMITTED"));

    let mut archived_task = dashboard_recent_task(&root, "serial archived", TaskStatus::Completed);
    archived_task.metadata.serial = true;
    archived_task.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    let mut archived_applied =
        dashboard_recent_task(&root, "serial archived applied", TaskStatus::Completed);
    archived_applied.metadata.serial = true;
    mark_recent_task_committed(&mut archived_applied);
    archived_applied.metadata.updated_at = OffsetDateTime::UNIX_EPOCH;
    let mut archived_app = test_app(root);
    archived_app.recent_tasks = vec![archived_task, archived_applied];
    archived_app.open_core_tab(MainView::ArchivedTasks);

    let archived_text = render_to_text(&mut archived_app, 180, 34);

    assert!(archived_text.contains("COMPLETED"));
    assert!(archived_text.contains("COMMITTED"));
    assert!(!archived_text.contains("SERIAL COMPLETED"));
    assert!(!archived_text.contains("SERIAL COMMITTED"));
}

#[tokio::test]
async fn dashboard_resume_dependency_waiting_run_enqueues_without_error() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
                && active.phase == super::super::scheduler::ActiveTaskPhase::Queued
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
async fn dashboard_resume_rejects_unsupported_dependency_history() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
    fs::write(&legacy_audit, "{}").unwrap();
    let path = task_metadata_path(&blocked.task_dir);
    let original = fs::read(&path).unwrap();
    let task_id = blocked.metadata.id;
    app.recent_tasks = vec![blocked.clone(), running.clone()];
    insert_scheduler_task(
        &mut app,
        &running,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_some());
    assert!(
        !app.active_tasks
            .values()
            .any(|active| active.task_id == Some(task_id))
    );
    assert!(ArtifactStore::open(&root, task_id).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read_to_string(legacy_audit).unwrap(), "{}");
}

#[test]
fn scheduler_counts_running_slots_and_promotes_queued_fifo() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
    active_running.phase = super::super::scheduler::ActiveTaskPhase::Running;
    app.active_tasks.insert(running_key, active_running);

    assert_eq!(app.active_task_slot_count(), 1);
    assert_eq!(app.next_queued_task_key(), Some(older_key));
}

#[test]
fn scheduler_dependency_waiting_tasks_do_not_consume_slots_or_block_later_tasks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    let normal_key = insert_scheduler_task(
        &mut app,
        &normal,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    assert_eq!(app.active_task_slot_count(), 0);
    assert_eq!(app.next_queued_task_key(), Some(normal_key));
    assert_eq!(
        app.active_tasks[&waiting_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_blocked_task_releases_single_slot_and_requires_explicit_recovery() {
    use super::super::scheduler::ActiveTaskPhase;
    for before_execution in [true, false] {
        let (_temp, root) = temp_root();
        let (mut app, tx, _) = test_app_with_channels(root.clone());
        app.max_active_tasks = 1;
        let now = OffsetDateTime::now_utc();
        let mut prerequisite = queued_recent_task(&root, "prerequisite", now);
        prerequisite.metadata.status = TaskStatus::Failed;
        write_json(
            task_metadata_path(&prerequisite.task_dir),
            &prerequisite.metadata,
        )
        .unwrap();
        let mut blocked = queued_recent_task(&root, "blocked workflow", now);
        let phase = if before_execution {
            blocked.metadata.depends_on.push(prerequisite.metadata.id);
            blocked.metadata.status = TaskStatus::WaitingForDependencies;
            ActiveTaskPhase::Queued
        } else {
            blocked.metadata.status = TaskStatus::Running;
            ActiveTaskPhase::Running
        };
        write_json(task_metadata_path(&blocked.task_dir), &blocked.metadata).unwrap();
        write_resume_manifest(&blocked);
        let next = queued_recent_task(&root, "eligible", now + time::Duration::seconds(1));
        write_resume_manifest(&next);
        app.refresh_tasks();
        let key = insert_scheduler_task(&mut app, &blocked, phase);
        let tab_id = app.attach_active_task_tab(key, None, "blocked workflow".into());
        app.active_tasks.get_mut(&key).unwrap().tab_id = Some(tab_id);
        app.selected_task_card = Some(TaskCardSelection::Active(key));

        let id = blocked.metadata.id;
        let store = ArtifactStore::open(&root, id).unwrap();
        if !before_execution {
            store
                .set_task_status(&mut blocked.metadata, TaskStatus::Blocked)
                .unwrap();
            app.handle_tui_message_with_sender(
                TuiMessage::Task(TuiTaskMessage::Finished {
                    task_key: key,
                    result: Ok(crate::task_runner::TaskOutcome::from_store(
                        &store,
                        &blocked.metadata,
                    )),
                }),
                &tx,
            );
        }
        app.try_start_queued_tasks(&tx);
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Blocked);
        assert!(app.active_task_key_for_task_id(id).is_none());
        assert_eq!(app.selected_task_card, Some(TaskCardSelection::Recent(id)));
        assert!(
            matches!(&app.tab_by_id(tab_id).unwrap().kind, MainTabKind::Task(tab) if tab.task_id == id)
        );
        let next_key = app.active_task_key_for_task_id(next.metadata.id).unwrap();
        assert_admission_pending(&app.active_tasks[&next_key]);

        if before_execution {
            // Older tasks stored only the dependency ID and Blocked status.
            let mut legacy = store.read_metadata().unwrap();
            legacy.dependency_blocker = None;
            store
                .write_runtime_metadata_preserving_user_fields(&mut legacy)
                .unwrap();
            app.refresh_tasks();
            let reason = app
                .recent_task(id)
                .unwrap()
                .metadata
                .dependency_blocker
                .as_deref()
                .unwrap();
            assert!(reason.contains("failed"));
            assert!(reason.contains(&prerequisite.metadata.id.to_string()));
        }
        prerequisite.metadata.status = TaskStatus::Completed;
        write_json(
            task_metadata_path(&prerequisite.task_dir),
            &prerequisite.metadata,
        )
        .unwrap();
        drop(app);
        let (mut restarted, tx, _) = test_app_with_channels(root);
        restarted.refresh_tasks();
        if before_execution {
            let reason = restarted
                .recent_task(id)
                .unwrap()
                .metadata
                .dependency_blocker
                .as_deref()
                .unwrap();
            assert!(reason.contains("Resume explicitly"));
            assert!(reason.contains(&prerequisite.metadata.id.to_string()));
        }
        restarted.restore_queued_tasks(&tx);
        assert!(restarted.active_task_key_for_task_id(id).is_none());
        assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Blocked);
        restarted.open_core_tab(MainView::Dashboard);
        let buffer = render_to_buffer(&mut restarted, 180, 42);
        let heading = text_position(&buffer, "Queued").unwrap();
        let card = main_hit_with_scope(&restarted, TaskDetailHitScope::Dashboard, |kind| {
            matches!(kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(task)) if *task == id)
        });
        assert!(heading.1 < card.area.y);
        if let Some(active) = text_position(&buffer, "Active") {
            assert!(card.area.y < active.1);
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_starts_mutating_task_while_another_mutating_task_runs() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&candidate_key]);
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
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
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
    let manifest = super::super::scheduler::TuiLaunchManifest::start_workflow(
        candidate.metadata.workflow_id.clone(),
        candidate.metadata.input.clone().unwrap(),
        1,
        TaskOptions::default(),
    );
    super::super::scheduler::write_tui_launch_manifest(&candidate.task_dir, &manifest).unwrap();
    let limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    publish_zero_baseline(&mut app, &limits);
    app.recent_tasks = history;
    publish_usage_limits(&mut app, limits);
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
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

    assert_admission_pending(&app.active_tasks[&candidate_key]);
    assert!(app.active_tasks[&candidate_key].limit_risk_accepted);
    assert!(
        app.active_tasks[&candidate_key]
            .pending_limit_risk_confirmation
            .is_none()
    );
}

#[test]
fn scheduler_limit_risk_defers_early_reading_until_first_dashboard_publication() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached = cached_codex_limit_snapshot(now, None);
    save_usage_limit_estimate_snapshot(&root, &cached).unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    let generation = app.task_dashboard_projection.begin_refresh().unwrap();
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(98.0, 0.0, None, None)],
    );
    assert_eq!(app.usage_limit_estimate_snapshot.as_ref(), Some(&cached));
    assert_eq!(load_usage_limit_estimate_snapshot(&root).0, Some(cached));
    let observed_at = app.pending_limit_observations[&LimitWindowKind::FiveHour]
        .reading
        .observed_at;
    let snapshot = TaskDashboardSnapshot {
        tasks: vec![completed_priced_limit_history_task(&root, "wf", now, 4)],
        ..Default::default()
    };
    app.handle_projection_message(
        TuiProjectionMessage::TaskDashboard {
            generation,
            result: Ok(Box::new(snapshot)),
        },
        None,
    );
    let fresh = app.current_limit_estimates([], observed_at);
    assert_eq!(fresh[0].windows[0].cached_estimated_at, None);
    assert_eq!(fresh[0].windows[0].remaining_usd, 1.0);
    assert_eq!(
        load_usage_limit_estimate_snapshot(&root).0,
        app.usage_limit_estimate_snapshot
    );
    app.refresh_tasks();
    assert_eq!(app.current_limit_estimates([], observed_at), fresh);
}

#[test]
fn scheduler_limit_risk_early_zero_supersedes_the_cached_window_immediately() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached = cached_codex_limit_snapshot(now, None);
    save_usage_limit_estimate_snapshot(&root, &cached).unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(0.0, 50.0, None, None)],
    );
    assert!(app.current_limit_estimates([], now).is_empty());
    assert!(
        !load_usage_limit_estimate_snapshot(&root)
            .0
            .unwrap()
            .has_valid_window(now)
    );
}

#[test]
fn scheduler_limit_risk_separates_providers_within_each_historical_step() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = time::macros::datetime!(2026-12-15 12:00 UTC);
    for _ in 0..5 {
        let mut task = completed_priced_limit_history_task(&root, "wf", now, 3).metadata;
        let mut parent = dashboard_harness_invocation_audit(
            "plan",
            1,
            HarnessInvocationStatus::Completed,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read: 2_000_000,
                ..Default::default()
            },
        );
        parent.completed_at = Some(now);
        let mut conflict = dashboard_harness_invocation_audit(
            "resolve-conflict",
            2,
            HarnessInvocationStatus::Completed,
            "Gemini 4 Neon (High)",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..Default::default()
            },
        );
        conflict.completed_at = Some(now);
        conflict.harness = HarnessKind::Antigravity;
        conflict.actual.as_mut().unwrap().provider = None;
        task.steps[0].latest_harness_invocation = Some((&conflict).into());
        record_test_step_executions(&mut task);
        let store = ArtifactStore::create(&root, &task).unwrap();
        store
            .write_harness_invocations("plan", &[parent, conflict])
            .unwrap();
    }
    app.refresh_tasks();
    let tasks = app.limit_tasks([]);
    for (harness, expected) in [(HarnessKind::Codex, 3.5), (HarnessKind::Antigravity, 3.0)] {
        let observation = LimitWindowObservation {
            kind: LimitWindowKind::FiveHour,
            used_percent: 90.0,
            resets_at_epoch_secs: None,
            observed_at: now,
        };
        let spend = observation.spend(
            &tasks,
            &[],
            harness,
            now,
            super::super::PricingPeriod::at(now),
        );
        assert_eq!(spend, 5.0 * expected);
        let window = LimitWindowDollarEstimate {
            kind: observation.kind,
            full_limit_usd: spend / 0.9,
            remaining_usd: spend / 9.0,
            used_percent: observation.used_percent,
            cached_estimated_at: None,
        };
        let mut candidate = completed_priced_limit_history_task(&root, "wf", now, 0).metadata;
        candidate.status = TaskStatus::Queued;
        candidate.steps[0].status = StepStatus::Pending;
        candidate.steps[0].latest_harness_invocation = None;
        candidate.steps[0].harness = Some(harness);
        let input = TaskCostForecastInput::new(
            candidate,
            TaskOptions::default(),
            Default::default(),
            HarnessCatalog::with_static_fallbacks(),
        );
        let limits = [LimitDollarEstimate {
            harness,
            windows: vec![window],
        }];
        let risk = assess_limit_risk(&tasks, &limits, &[], &input, now).unwrap();
        assert_eq!(risk.candidate_upper_usd, expected);
    }
}

#[test]
fn scheduler_limit_risk_counts_question_calls_in_the_current_attempt() {
    let (_temp, root) = temp_root();
    let now = time::macros::datetime!(2026-12-15 12:00 UTC);
    let history = (0..5)
        .map(|_| completed_priced_limit_history_task(&root, "wf", now, 10))
        .collect::<Vec<_>>();
    let mut task = completed_priced_limit_history_task(&root, "wf", now, 10).metadata;
    let call = |index, status, tokens_read| {
        let mut audit = dashboard_harness_invocation_audit(
            "plan",
            index,
            status,
            "gpt-5.3-codex",
            StepUsageMetrics {
                tokens_read,
                ..Default::default()
            },
        );
        audit.attempt = 2;
        audit
    };
    let mut failed = call(1, HarnessInvocationStatus::Failed, 6_000_000);
    failed.attempt = 1;
    failed.completed_at = Some(now - time::Duration::hours(6));
    let mut question = call(2, HarnessInvocationStatus::WaitingForUser, 3_000_000);
    question.completed_at = Some(now - time::Duration::minutes(5));
    let running = call(3, HarnessInvocationStatus::Running, 1_000_000);
    task.status = TaskStatus::Running;
    let step = &mut task.steps[0];
    step.status = StepStatus::Running;
    step.completed_at = None;
    step.attempts = 2;
    step.latest_harness_invocation = Some((&running).into());
    record_test_step_executions(&mut task);
    task.updated_at = now;
    let store = ArtifactStore::create(&root, &task).unwrap();
    let first = crate::artifacts::task_execution_file_path(
        store.root(),
        &task.step_executions[0].execution_dir,
        "harness-invocations.json",
    );
    write_json(first, &[failed]).unwrap();
    store
        .write_harness_invocations("plan", &[question, running])
        .unwrap();
    let mut input = TaskCostForecastInput::new(
        task,
        TaskOptions::default(),
        Default::default(),
        HarnessCatalog::with_static_fallbacks(),
    );
    input.load_prior_calls(&store);
    let (_, limits) = measured_limits(
        &[input.limit_task()],
        &[],
        &[codex_available_limit_entry(90.0, 90.0, None, None)],
        now,
    );
    // The failed 6M are outside the five-hour window but still count this week.
    assert_eq!(limits[0].windows[0].full_limit_usd, 700.0 / 90.0);
    assert_eq!(limits[0].windows[1].full_limit_usd, 1750.0 / 90.0);
    let tasks = limit_task_metadata(&history, []);
    let risk = assess_limit_risk(&tasks, &limits, &[], &input, now).unwrap();
    assert_eq!(risk.candidate_upper_usd, 10.5);
    assert_eq!(risk.window, LimitWindowKind::FiveHour);
}

#[test]
fn scheduler_limit_risk_tracks_windows_and_cache_freshness_independently() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let reset = (now + time::Duration::HOUR).unix_timestamp();
    let both = |five, weekly| vec![codex_available_limit_entry(five, weekly, Some(reset), None)];
    publish_usage_limits(&mut app, both(20.25, 80.5));
    app.recent_tasks
        .push(completed_priced_limit_history_task(&root, "wf", now, 2));
    publish_usage_limits(&mut app, both(22.25, 81.75));
    let measured = app.current_limit_estimates([], now);
    assert_eq!(measured[0].windows.len(), 1);
    assert_eq!(measured[0].windows[0].full_limit_usd, 175.0);
    app.recent_tasks
        .push(completed_priced_limit_history_task(&root, "wf", now, 2));
    publish_usage_limits(&mut app, both(22.25, 82.5));
    let mut partial = both(22.25, 0.0);
    let HarnessLimitStatus::CodexUsage(details, _) = &mut partial[0].status else {
        unreachable!()
    };
    details
        .windows
        .retain(|w| w.duration_mins == CODEX_FIVE_HOUR_WINDOW_MINS);
    publish_usage_limits(&mut app, partial);
    let measured = app.current_limit_estimates([], now);
    let windows = &measured[0].windows;
    assert_eq!(windows[0].cached_estimated_at, None);
    assert!(windows[1].cached_estimated_at.is_some());
    assert_eq!(windows[1].full_limit_usd, 350.0);
    let mut restarted = test_app(root.clone());
    restarted.recent_tasks = app.recent_tasks.clone();
    let cached = restarted.current_limit_estimates([], now);
    assert_eq!(cached[0].windows[0].remaining_usd, windows[0].remaining_usd);
    assert_eq!(cached[0].windows[1], windows[1]);
    publish_usage_limits(&mut restarted, both(0.0, 82.5));
    assert_eq!(
        restarted.chart_limit_allowances(now),
        Some([None, Some(350.0)])
    );
    restarted
        .recent_tasks
        .push(completed_priced_limit_history_task(&root, "wf", now, 2));
    publish_usage_limits(&mut restarted, both(2.0, 83.5));
    assert_eq!(
        restarted.chart_limit_allowances(now),
        Some([Some(175.0), Some(350.0)])
    );
    publish_usage_limits(
        &mut restarted,
        vec![codex_available_limit_entry(
            3.0,
            83.5,
            Some(reset + 1),
            None,
        )],
    );
    assert_eq!(
        restarted.chart_limit_allowances(now),
        Some([None, Some(350.0)])
    );
    restarted.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::BankedResetOutcome {
        message: "Reset applied.".into(),
        applied: true,
    }));
    assert!(
        !load_usage_limit_estimate_snapshot(&root)
            .0
            .unwrap()
            .has_valid_window(now)
    );
}

#[test]
fn scheduler_limit_risk_reprices_nonzero_baseline_and_pending_spending_on_restart() {
    let (_temp, root) = temp_root();
    let boundary = time::macros::datetime!(2027-03-01 08:00 UTC);
    let before = boundary - time::Duration::minutes(5);
    let mut app = test_app(root.clone());
    let usage = || {
        let mut task = completed_priced_limit_history_task(&root, "wf", before, 1);
        let call = task.metadata.steps[0]
            .latest_harness_invocation
            .as_mut()
            .unwrap();
        call.actual_model = Some("gpt-6.2-sol".into());
        call.actual_service_tier = Some("ultrafast".into());
        task
    };
    app.recent_tasks = vec![usage()];
    app.harness_limits = vec![codex_available_limit_entry(80.0, 80.0, None, None)];
    app.observe_usage_limits(before);
    app.recent_tasks.push(usage());
    app.observe_usage_limits(before + time::Duration::MINUTE);
    assert_eq!(app.chart_limit_allowances(before), Some([None, None]));
    app.harness_limits = vec![codex_available_limit_entry(82.0, 80.0, None, None)];
    app.observe_usage_limits(before + time::Duration::minutes(2));
    app.recent_tasks.push(usage());
    app.observe_usage_limits(before + time::Duration::minutes(3));
    assert_eq!(
        app.chart_limit_allowances(before),
        Some([Some(300.0), None])
    );

    let mut restarted = test_app(root.clone());
    restarted.recent_tasks = app.recent_tasks;
    let cached = restarted.current_limit_estimates([], boundary);
    assert_eq!(cached[0].windows[0].full_limit_usd, 600.0);
    assert_eq!(cached[0].windows[0].remaining_usd, 96.0);
    restarted.harness_limits = vec![codex_available_limit_entry(82.0, 82.0, None, None)];
    restarted.observe_usage_limits(boundary);
    let fresh = restarted.current_limit_estimates([], boundary);
    assert_eq!(fresh[0].windows[0].remaining_usd, 96.0);
    assert_eq!(fresh[0].windows[1].full_limit_usd, 1200.0);
    assert_eq!(fresh[0].windows[1].remaining_usd, 216.0);
}

#[test]
fn scheduler_limit_risk_waits_for_last_finished_task() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    app.harness_limits = vec![codex_available_limit_entry(80.0, 80.0, None, None)];
    app.observe_usage_limits(now - time::Duration::MINUTE);
    let task = completed_priced_limit_history_task(&root, "wf", now, 2);
    app.runtime_tx = Some(test_channels().0);
    app.pending_finishes.push(super::super::app::PendingFinish {
        task_id: task.metadata.id,
        status: Some(TaskStatus::Completed),
        suppress_step_failure_dialog: false,
    });
    app.request_workflow_refresh(false);
    app.harness_limits = vec![codex_available_limit_entry(82.0, 82.0, None, None)];
    app.observe_usage_limits(now);
    publish_limit_dashboard(&mut app, vec![task]);
    assert_eq!(
        app.chart_limit_allowances(now),
        Some([Some(175.0), Some(175.0)])
    );
}

#[test]
fn scheduler_limit_risk_preserves_usage_when_invocation_finishes_after_reading() {
    check_delayed_limit_update(true);
}

#[test]
fn scheduler_limit_risk_deducts_running_usage_after_reading_once() {
    check_delayed_limit_update(false);
}

#[test]
fn scheduler_limit_risk_launch_during_pending_reading_keeps_later_spend_separate() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let at = time::macros::datetime!(2026-12-15 12:00 UTC);
    let mut task = running_limit_task(&root, at);
    for (minute, percent, tokens) in [(0, 80.0, 10), (1, 82.0, 12), (2, 84.0, 16)] {
        let now = at + time::Duration::minutes(minute);
        update_limit_task(&mut task, now, tokens * 1_000_000);
        app.recent_tasks = vec![task.clone()];
        if minute == 2 {
            app.runtime_tx = Some(test_channels().0);
            insert_scheduler_task(
                &mut app,
                &task,
                super::super::scheduler::ActiveTaskPhase::Running,
            );
        }
        app.harness_limits = vec![codex_available_limit_entry(percent, percent, None, None)];
        app.observe_usage_limits(now);
    }
    let later = at + time::Duration::minutes(3);
    update_limit_task(&mut task, later, 18_000_000);
    let cached = app.current_limit_estimates([LimitTask::new(&task.metadata, None)], later);
    assert_eq!(cached[0].windows[0].remaining_usd, 21.0);
    publish_limit_dashboard(&mut app, vec![task]);
    let fresh = app.current_limit_estimates([], later);
    assert_eq!(fresh[0].windows[0].full_limit_usd, 262.5);
    assert_eq!(fresh[0].windows[0].remaining_usd, 38.5);
}

#[test]
fn scheduler_limit_risk_running_usage_spans_five_hour_reset() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let reset = time::macros::datetime!(2026-12-15 12:00 UTC);
    let before = reset - time::Duration::MINUTE;
    let after = reset + time::Duration::MINUTE;
    app.recent_tasks = vec![running_limit_task(&root, before)];
    app.harness_limits = vec![codex_available_limit_entry(
        99.0,
        80.0,
        Some(reset.unix_timestamp()),
        None,
    )];
    app.observe_usage_limits(before);
    let next = Some((reset + time::Duration::hours(5)).unix_timestamp());
    app.harness_limits = vec![codex_available_limit_entry(0.0, 80.0, next, None)];
    app.observe_usage_limits(reset);
    update_limit_task(&mut app.recent_tasks[0], after, 12_000_000);
    app.harness_limits = vec![codex_available_limit_entry(2.0, 82.0, next, None)];
    app.observe_usage_limits(after);
    assert_eq!(
        app.chart_limit_allowances(after),
        Some([Some(175.0), Some(175.0)])
    );
}

#[test]
fn scheduler_limit_risk_keeps_deductions_when_older_history_disappears() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    app.recent_tasks = vec![completed_priced_limit_history_task(&root, "old", now, 10)];
    app.harness_limits = vec![codex_available_limit_entry(80.0, 80.0, None, None)];
    app.observe_usage_limits(now);
    app.recent_tasks
        .push(completed_priced_limit_history_task(&root, "wf", now, 2));
    app.harness_limits = vec![codex_available_limit_entry(82.0, 82.0, None, None)];
    app.observe_usage_limits(now);
    app.recent_tasks
        .push(completed_priced_limit_history_task(&root, "wf", now, 4));
    let remaining =
        |app: &mut TuiApp| app.current_limit_estimates([], now)[0].windows[0].remaining_usd;
    assert_eq!(remaining(&mut app), 24.5);
    assert_eq!(remaining(&mut app), 24.5);
    let mut restarted = test_app(root.clone());
    assert_eq!(remaining(&mut restarted), 24.5);
    app.recent_tasks.remove(0);
    app.observe_usage_limits(now);
    assert_eq!(remaining(&mut app), 24.5);
    app.recent_tasks
        .push(completed_priced_limit_history_task(&root, "wf", now, 2));
    assert_eq!(remaining(&mut app), 21.0);
}

#[test]
fn scheduler_limit_risk_delayed_dashboard_preserves_running_usage() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let mut task = running_limit_task(&root, now);
    app.recent_tasks = vec![task.clone()];
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(50.0, 0.0, None, None)],
    );
    update_limit_task(&mut task, now + time::Duration::MINUTE, 12_000_000);
    let mut later = task.clone();
    later.metadata.id = uuid::Uuid::new_v4();
    later.metadata.steps[0]
        .latest_harness_invocation
        .as_mut()
        .unwrap()
        .started_at = task.metadata.updated_at + time::Duration::minutes(1);
    later.metadata.updated_at = task.metadata.updated_at + time::Duration::minutes(1);
    app.recent_tasks = vec![task.clone(), later];
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(52.0, 0.0, None, None)],
    );
    let measured = app.current_limit_estimates(
        [LimitTask::new(&task.metadata, None)],
        task.metadata.updated_at,
    );
    let window = &measured[0].windows[0];
    assert_eq!(window.full_limit_usd, 175.0);
    assert_eq!(window.remaining_usd, 84.0);
}

#[test]
fn scheduler_limit_risk_live_estimates_expire_and_failed_refresh_preserves_cache() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let reset = now + time::Duration::HOUR;
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(
            0.0,
            0.0,
            Some(reset.unix_timestamp()),
            None,
        )],
    );
    app.recent_tasks = vec![completed_priced_limit_history_task(
        &root,
        "wf",
        now - time::Duration::minutes(10),
        4,
    )];
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(
            50.0,
            25.0,
            Some(reset.unix_timestamp()),
            None,
        )],
    );
    app.recent_tasks
        .push(completed_priced_limit_history_task(&root, "wf", now, 1));
    let live = app.current_limit_estimates([], reset);
    assert_eq!(live[0].windows.len(), 1);
    let weekly = &live[0].windows[0];
    assert_eq!(weekly.kind, LimitWindowKind::Weekly);
    assert_eq!(weekly.cached_estimated_at, None);
    assert_eq!(weekly.full_limit_usd, 28.0);
    assert_eq!(weekly.remaining_usd, 19.25);

    publish_usage_limits(
        &mut app,
        vec![HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::Error {
                message: "unavailable".into(),
            },
        }],
    );
    let cached = &app.current_limit_estimates([], reset)[0].windows[0];
    assert_eq!(cached.remaining_usd, weekly.remaining_usd);
    assert!(cached.cached_estimated_at.is_some());
    assert_eq!(
        load_usage_limit_estimate_snapshot(&root).0,
        app.usage_limit_estimate_snapshot
    );
    publish_usage_limits(
        &mut app,
        vec![codex_available_limit_entry(0.0, 0.0, None, None)],
    );
    assert!(app.current_limit_estimates([], reset).is_empty());
    assert!(
        !load_usage_limit_estimate_snapshot(&root)
            .0
            .unwrap()
            .has_valid_window(reset)
    );
}

#[test]
fn scheduler_limit_risk_valid_cache_prompts_before_live_refresh() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached_at = now - time::Duration::minutes(12);
    save_usage_limit_estimate_snapshot(
        &root,
        &cached_codex_limit_snapshot(
            cached_at,
            Some((now + time::Duration::hours(1)).unix_timestamp()),
        ),
    )
    .unwrap();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    assert!(app.harness_limits.is_empty());
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "cached-risk",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "cached-risk",
        now,
        "cached risky start",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    app.recent_tasks = history;
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    let (message, action) = app.confirmation.as_ref().expect("limit risk confirmation");
    assert!(
        message.contains("may exhaust the Codex 5h limit"),
        "{message}"
    );
    assert!(
        message.contains("based on cached usage snapshot from"),
        "{message}"
    );
    assert!(matches!(
        action,
        ConfirmAction::ContinueLimitRisk { task_key } if *task_key == candidate_key
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_limit_risk_expired_cache_does_not_prompt() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached_at = now - LimitWindowKind::FiveHour.duration() - time::Duration::minutes(1);
    save_usage_limit_estimate_snapshot(&root, &cached_codex_limit_snapshot(cached_at, None))
        .unwrap();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "expired-cache-risk",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "expired-cache-risk",
        now,
        "expired cached risky start",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    app.recent_tasks = history;
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert!(app.confirmation.is_none());
    assert_admission_pending(&app.active_tasks[&candidate_key]);
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_limit_risk_live_estimates_override_cached_estimates() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let cached_at = now - time::Duration::minutes(5);
    save_usage_limit_estimate_snapshot(
        &root,
        &cached_codex_limit_snapshot(
            cached_at,
            Some((now + time::Duration::hours(1)).unix_timestamp()),
        ),
    )
    .unwrap();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 1;
    let limits = vec![codex_available_limit_entry(
        10.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "live-overrides-cache-risk",
                now - time::Duration::minutes(20),
                1,
            )
        })
        .collect::<Vec<_>>();
    let candidate = queued_mutating_recent_task(
        &root,
        "live-overrides-cache-risk",
        now,
        "live safe start",
        "# Plan\nUpdate src/lib.rs",
    );
    write_resume_manifest(&candidate);
    publish_zero_baseline(&mut app, &limits);
    app.recent_tasks = history;
    publish_usage_limits(&mut app, limits);
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert!(app.confirmation.is_none());
    assert_admission_pending(&app.active_tasks[&candidate_key]);
}

#[test]
fn scheduler_limit_risk_repeated_passes_keep_first_prompt() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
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
    let limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    publish_zero_baseline(&mut app, &limits);
    app.recent_tasks = history;
    publish_usage_limits(&mut app, limits);
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    let first_message = app
        .confirmation
        .as_ref()
        .map(|(message, _)| message.clone())
        .expect("limit risk confirmation");
    assert!(first_message.contains("adjusted remaining"));
    assert!(first_message.contains("last reported usage 90.0%"));
    let limits = vec![codex_available_limit_entry(
        99.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    publish_usage_limits(&mut app, limits);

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
        ConfirmAction::QuitAfterAbortAllTasks,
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
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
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
    let limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    publish_zero_baseline(&mut app, &limits);
    app.recent_tasks = history;
    publish_usage_limits(&mut app, limits);
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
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
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
    let limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    publish_zero_baseline(&mut app, &limits);
    app.recent_tasks = history;
    publish_usage_limits(&mut app, limits);
    app.recent_tasks.push(later.clone());
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    let later_key = insert_scheduler_task(
        &mut app,
        &later,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);
    app.recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == candidate.metadata.id)
        .unwrap()
        .metadata
        .serial = true;
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.try_start_queued_tasks(&app_tx);
    }

    assert_eq!(app.active_task_slot_count(), 0);
    assert_eq!(app.next_queued_task_key(), Some(candidate_key));
    assert_eq!(
        app.active_tasks[&candidate_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&later_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn scheduler_limit_risk_waiting_state_renders_in_ui() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
    let limits = vec![codex_available_limit_entry(
        90.0,
        0.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        None,
    )];
    publish_zero_baseline(&mut app, &limits);
    app.recent_tasks = history;
    publish_usage_limits(&mut app, limits);
    app.recent_tasks.push(candidate.clone());
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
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
    assert!(text.contains("Update src/lib.rs"), "{text}");
    app.activate_tab_by_index(0);
    let dashboard_text = render_to_text(&mut app, 120, 30);
    assert!(
        dashboard_text.contains("WAITING FOR LIMIT CONFIRMATION"),
        "{dashboard_text}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_missing_cached_limits_do_not_block_start() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert!(app.confirmation.is_none());
    assert_admission_pending(&app.active_tasks[&candidate_key]);
}

#[test]
fn scheduler_queued_launch_error_clears_pending_audit_codebase_request() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    let candidate = queued_recent_task(
        &root,
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID,
        OffsetDateTime::UNIX_EPOCH,
    );
    app.recent_tasks = vec![candidate.clone()];
    let candidate_key = insert_scheduler_task(
        &mut app,
        &candidate,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    app.pending_audit_codebase_extractors.insert(
        candidate.metadata.id,
        AuditCodebaseExtractorRequest {
            target: root.clone(),
            options: TaskOptions::default(),
            focus: "queue apply".to_owned(),
            deep: false,
            max_modules: 4,
            yes: false,
            findings_action: AuditFindingsAction::Dialog,
            min_severity: None,
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options: TaskOptions::default(),
        },
    );

    app.try_start_queued_tasks(&app_tx);

    assert!(!app.active_tasks.contains_key(&candidate_key));
    assert!(
        !app.pending_audit_codebase_extractors
            .contains_key(&candidate.metadata.id)
    );
    assert!(app.error_message.is_some());
    let metadata: TaskMetadata = read_json(task_metadata_path(&candidate.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Stopped);
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_live_hydration_replaces_dependency_waiting_record_with_runnable_task() {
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
    app.recent_tasks = vec![waiting.clone(), dependency];

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(
        app.active_tasks.values().next().unwrap().task_id,
        Some(waiting.metadata.id)
    );

    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    write_resume_manifest(&normal);
    app.refresh_tasks();
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(normal.metadata.id));
    assert_ne!(active.task_id, Some(waiting.metadata.id));
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_live_hydration_keeps_newly_unblocked_waiting_task_ahead_of_later_task() {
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
    app.recent_tasks = vec![waiting.clone(), dependency.clone()];

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(
        app.active_tasks.values().next().unwrap().task_id,
        Some(waiting.metadata.id)
    );

    let mut dependency_metadata = dependency_store.read_metadata().unwrap();
    dependency_store
        .set_task_status(&mut dependency_metadata, TaskStatus::Completed)
        .unwrap();
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(2),
    );
    write_resume_manifest(&normal);
    app.refresh_tasks();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.try_start_queued_tasks(&tx);
    assert!(app.awaiting_dependency_refresh);
    app.try_start_queued_tasks(&tx);
    assert_eq!(app.active_task_slot_count(), 0);
    app.handle_tui_message_with_sender(rx.recv().await.unwrap(), &tx);
    assert!(!app.awaiting_dependency_refresh);
    app.try_start_queued_tasks(&tx);
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(waiting.metadata.id));
    assert_ne!(active.task_id, Some(normal.metadata.id));
    assert_admission_pending(active);
    let waiting_metadata: TaskMetadata = read_json(task_metadata_path(&waiting.task_dir)).unwrap();
    assert_eq!(waiting_metadata.status, TaskStatus::Queued);
}

#[test]
fn scheduler_serial_waits_behind_running_run_and_blocks_later_normal_tasks() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    let serial_key = insert_scheduler_task(
        &mut app,
        &serial,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    let normal_key = insert_scheduler_task(
        &mut app,
        &normal,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    assert_eq!(app.next_queued_task_key(), Some(serial_key));
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_starts_serial_only_when_no_run_is_active() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.max_active_tasks = 3;
    let serial = queued_recent_task_with_serial(&root, "serial", OffsetDateTime::UNIX_EPOCH, true);
    let normal = queued_recent_task(
        &root,
        "normal",
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1),
    );
    write_resume_manifest(&serial);
    app.recent_tasks = vec![normal.clone(), serial.clone()];
    let serial_key = insert_scheduler_task(
        &mut app,
        &serial,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    let normal_key = insert_scheduler_task(
        &mut app,
        &normal,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&serial_key]);
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn scheduler_normal_tasks_do_not_start_while_serial_run_is_active() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    let normal_key = insert_scheduler_task(
        &mut app,
        &normal,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    assert!(app.has_running_serial_run());
    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_multiple_serial_tasks_execute_one_at_a_time() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
    let first_key = insert_scheduler_task(
        &mut app,
        &first,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );
    let second_key = insert_scheduler_task(
        &mut app,
        &second,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&first_key]);
    assert_eq!(
        app.active_tasks[&second_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn scheduler_persists_serial_predecessors_when_enqueuing_serial_run() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Running,
    );

    let outcome = crate::task_runner::TaskOutcome {
        task_id: serial.metadata.id,
        status: serial.metadata.status,
        task_dir: serial.task_dir.clone(),
    };
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::serial());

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

    let manifest = super::super::scheduler::read_tui_launch_manifest(&serial.task_dir).unwrap();
    assert_eq!(manifest.serial_predecessors(), [earlier.metadata.id]);
}

#[test]
fn scheduler_nonserial_launch_manifest_omits_serial_predecessors() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Running,
    );

    let outcome = crate::task_runner::TaskOutcome {
        task_id: normal.metadata.id,
        status: normal.metadata.status,
        task_dir: normal.task_dir.clone(),
    };
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());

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

    let manifest_value: serde_json::Value = read_json(
        super::super::scheduler::tui_launch_manifest_path(&normal.task_dir),
    )
    .unwrap();
    assert!(manifest_value.get("serial_predecessors").is_none());
}

#[test]
fn scheduler_serial_waits_for_completed_predecessor_pending_apply_and_blocks_later_runs() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );
    let normal_key = insert_scheduler_task(
        &mut app,
        &normal,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_starts_after_predecessor_apply_queue_succeeds() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&serial_key]);
}

#[test]
fn scheduler_serial_apply_problem_stays_queued_and_blocks_later_runs() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );
    let normal_key = insert_scheduler_task(
        &mut app,
        &normal,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(
        app.active_tasks[&normal_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    let metadata: TaskMetadata = read_json(task_metadata_path(&serial.task_dir)).unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_starts_after_predecessor_reaches_applied() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&serial_key]);
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_does_not_wait_for_completed_noop_predecessor() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&serial_key]);
}

#[tokio::test(flavor = "current_thread")]
async fn scheduler_serial_waits_through_queue_rework_until_predecessor_applies() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        super::super::scheduler::ActiveTaskPhase::Queued,
        [predecessor.metadata.id],
    );

    app.try_start_queued_tasks(&app_tx);

    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );

    set_recent_task_status(&mut predecessor, TaskStatus::Queued);
    write_resume_manifest(&predecessor);
    app.recent_tasks = vec![serial.clone(), predecessor.clone()];
    let predecessor_key = insert_scheduler_task(
        &mut app,
        &predecessor,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&predecessor_key]);
    assert_eq!(
        app.active_tasks[&serial_key].phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );

    app.active_tasks.remove(&predecessor_key);
    set_recent_task_status(&mut predecessor, TaskStatus::Completed);
    mark_recent_task_committed(&mut predecessor);
    app.recent_tasks = vec![serial.clone(), predecessor];

    app.try_start_queued_tasks(&app_tx);

    assert_admission_pending(&app.active_tasks[&serial_key]);
}

#[test]
fn scheduler_blocks_serial_task_with_an_unfinished_removed_harness_predecessor() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    let prior = queued_recent_task(&root, "prior", OffsetDateTime::UNIX_EPOCH);
    write_resume_manifest_with_serial_predecessors(&prior, []);
    let path = crate::launch_manifest::tui_launch_manifest_path(&prior.task_dir);
    let mut manifest: serde_json::Value = read_json(&path).unwrap();
    manifest["options"]["step_harness_overrides"]["plan"] =
        serde_json::json!({"harness": "opencode"});
    write_json(&path, &manifest).unwrap();
    let serial = queued_recent_task_with_serial(&root, "serial", OffsetDateTime::now_utc(), true);
    write_resume_manifest_with_serial_predecessors(&serial, [prior.metadata.id]);
    app.recent_tasks = vec![serial.clone()];

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);
    let metadata = ArtifactStore::open(&root, serial.metadata.id)
        .unwrap()
        .read_metadata()
        .unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert!(metadata.dependency_blocker.unwrap().contains("opencode"));
    assert!(app.active_tasks.is_empty());
    assert_eq!(read_json::<serde_json::Value>(&path).unwrap(), manifest);
}

#[test]
fn github_sync_report_enqueues_auto_started_tasks_for_scheduler() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "initial\n").unwrap();
    commit_all(&root, "initial");
    let source = GitHubTaskSource {
        repo: GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 123,
        issue_number: 45,
        issue_url: "https://github.com/owner/repo/issues/45".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        labels: vec!["forgra".to_owned()],
    };
    let input = WorkflowInput {
        user_prompt: "Fix issue".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    let outcome = TaskRunner::new(
        crate::workflows::built_in_registry().unwrap(),
        HarnessAdapterMap::new(),
    )
    .prepare_start_with_storage_base(
        "ask",
        input,
        1,
        TaskOptions::default()
            .with_labels(vec!["forgra".to_owned()])
            .with_github_source(source),
        Some(&root),
    )
    .unwrap();
    let mut app = test_app(root);

    let queued = app.enqueue_connector_auto_started_tasks(&[ConnectorAutoStartedTask {
        task_id: outcome.task_id,
        task_dir: outcome.task_dir.clone(),
        workflow_id: "ask".to_owned(),
        prompt: "Fix issue".to_owned(),
        connector_id: "github".to_owned(),
    }]);

    assert_eq!(queued, 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(outcome.task_id));
    assert_eq!(
        active.phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    let manifest: serde_json::Value = read_json(super::super::scheduler::tui_launch_manifest_path(
        &outcome.task_dir,
    ))
    .unwrap();
    assert_eq!(manifest["operation"], "start");
    assert_eq!(manifest["workflow_id"], "ask");
    assert_eq!(manifest["options"]["labels"], json!(["forgra"]));
    assert_eq!(
        manifest["options"]["github_source"]["issue_number"],
        json!(45)
    );
}

#[test]
fn auto_started_automation_task_hydrates_into_scheduler_window() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    fs::write(root.join("README.md"), "initial\n").unwrap();
    commit_all(&root, "initial");
    let automation_source = crate::artifacts::AutomationTaskSource {
        rule_id: "nightly".to_owned(),
        trigger_kind: crate::artifacts::AutomationTriggerKind::Schedule,
        fire_key: "schedule:nightly:test".to_owned(),
        fired_at: OffsetDateTime::UNIX_EPOCH,
        tracker_issue: None,
    };
    let input = WorkflowInput {
        user_prompt: "Fix issue".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    };
    let outcome = TaskRunner::new(
        crate::workflows::built_in_registry().unwrap(),
        HarnessAdapterMap::new(),
    )
    .prepare_start_with_storage_base(
        "ask",
        input,
        1,
        TaskOptions::default().with_automation_source(automation_source),
        Some(&root),
    )
    .unwrap();
    let mut app = test_app(root);
    app.max_active_tasks = 1;

    let queued = app.enqueue_connector_auto_started_tasks(&[ConnectorAutoStartedTask {
        task_id: outcome.task_id,
        task_dir: outcome.task_dir.clone(),
        workflow_id: "ask".to_owned(),
        prompt: "Fix issue".to_owned(),
        connector_id: "github".to_owned(),
    }]);

    assert_eq!(queued, 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.task_id, Some(outcome.task_id));
    assert_eq!(
        active.phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert!(super::super::scheduler::tui_launch_manifest_path(&outcome.task_dir).exists());
}

#[test]
fn audit_findings_queue_now_uses_captured_workflow_options_and_summary_dependency() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (summary_task_id, _) = write_completed_audit_codebase_summary_task(
        &root,
        json!({
            "summary": "Ready.",
            "findings": []
        }),
    );
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.audit_findings_dialogs.push_back(AuditFindingsDialog {
        summary_task_id,
        target: root.clone(),
        workflow_id: "ask".to_owned(),
        options: TaskOptions::with_step_harness_overrides([(
            "ask".to_owned(),
            StepHarnessOverride {
                model: Some("gpt-captured-fix".to_owned()),
                ..StepHarnessOverride::default()
            },
        )])
        .with_depends_on([dependency]),
        summary: "Audit found test gap.".to_owned(),
        empty_message: None,
        min_severity: None,
        findings: vec![audit_finding_item(
            "Add queue retry coverage",
            "medium",
            "Queue",
            "Add queue retry coverage and run cargo test.",
        )],
        gaps: Vec::new(),
        filter: AuditCardFilter::Actionable,
        selected: 0,
        selected_action: AuditFindingAction::Backlog,
        scroll: 0,
    });
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 130, 28);
    assert!(text.contains("[ Backlog ]"), "{text}");
    assert!(text.contains("[ Enqueue ]"), "{text}");
    assert!(!text.contains("Audit Finding Fix"), "{text}");
    let enqueue_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Enqueue);
    assert!(enqueue_hit.enabled);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        enqueue_hit.area.x,
        enqueue_hit.area.y,
    ));

    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    assert_eq!(metadata.workflow_id, "ask");
    assert_eq!(
        metadata.input.as_ref().unwrap().user_prompt,
        "Add queue retry coverage and run cargo test."
    );
    assert_eq!(
        metadata.depends_on.iter().copied().collect::<BTreeSet<_>>(),
        BTreeSet::from([dependency, summary_task_id])
    );
    let ask_step = metadata.graph.as_ref().unwrap().step("ask").unwrap();
    assert_eq!(ask_step.harness_role, Some(HarnessRole::WorkflowAsk));
    let manifest =
        super::super::scheduler::read_tui_launch_manifest(active.task_dir.as_ref().unwrap())
            .unwrap();
    assert_eq!(
        manifest
            .workflow_options()
            .unwrap()
            .harness_override_for_step("ask")
            .and_then(|override_config| override_config.model.as_deref()),
        Some("gpt-captured-fix")
    );
    assert!(matches!(
        app.audit_findings_dialogs[0].findings[0].created,
        Some(AuditFindingCreatedTask::Queued(id)) if id == metadata.id
    ));

    let after = render_to_text(&mut app, 130, 28);
    assert!(after.contains("[ Queued ]"), "{after}");
    assert!(!after.contains("[ Enqueue ]"), "{after}");
    let disabled_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Enqueue);
    assert!(!disabled_hit.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        disabled_hit.area.x,
        disabled_hit.area.y,
    ));
    assert_eq!(app.active_tasks.len(), 1);
}

#[test]
fn serial_slash_launches_selected_workflow_as_serial_from_interactive_mode() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.mode = ComposerMode::Interactive;
    app.composer.workflow_id = "ask".to_owned();
    app.workflow_git_delivery
        .insert("ask".to_owned(), TaskDeliveryOptions::current_branch(true));
    render_to_text(&mut app, 140, 30);
    app.composer.prompt = "/serial explain this module".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(active.workflow_id, "ask");
    let metadata: TaskMetadata =
        read_json(task_metadata_path(active.task_dir.as_ref().unwrap())).unwrap();
    assert_eq!(metadata.workflow_id, "ask");
    assert_eq!(
        metadata
            .input
            .as_ref()
            .map(|input| input.user_prompt.as_str()),
        Some("explain this module")
    );
    assert_same_path(&metadata.target, &root);
    assert!(metadata.serial);
    assert_eq!(
        metadata.git_delivery,
        Some(TaskDeliveryOptions::current_branch(true))
    );
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
}

#[test]
fn serial_slash_empty_prompt_sets_error_and_keeps_prompt() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.prompt = "/serial   ".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.error_message.as_deref(), Some("task is required"));
    assert_eq!(app.composer.prompt, "/serial   ");
    assert!(app.active_tasks.is_empty());
}

#[test]
fn for_each_literal_default_parallel_creates_non_serial_item_tasks_immediately() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.workflow_git_delivery
        .insert("ask".to_owned(), TaskDeliveryOptions::task_branch(false));
    render_to_text(&mut app, 140, 30);
    app.composer.prompt = "/for-each --items [alpha,beta,gamma] --do 'Review {{item}}'".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 3);
    assert!(app.pending_for_each_extractors.is_empty());
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    let active_tasks = app.active_tasks.values().collect::<Vec<_>>();
    assert!(
        active_tasks
            .iter()
            .all(|active| active.phase == super::super::scheduler::ActiveTaskPhase::Queued)
    );
    assert!(active_tasks.iter().all(|active| active.tab_id.is_none()));
    assert!(active_tasks.iter().all(|active| active.detached));
    assert_eq!(
        active_tasks
            .iter()
            .map(|active| active.prompt.as_deref())
            .collect::<Vec<_>>(),
        vec![
            Some("Review alpha"),
            Some("Review beta"),
            Some("Review gamma")
        ]
    );

    let metadata = active_tasks
        .iter()
        .map(|active| read_active_task_metadata(active))
        .collect::<Vec<_>>();
    for task in &metadata {
        assert_single_step_ask(task);
    }
    for (index, (metadata, item)) in metadata.iter().zip(["alpha", "beta", "gamma"]).enumerate() {
        let expected_prompt = format!("Review {item}");
        assert_eq!(metadata.status, TaskStatus::Queued);
        assert_eq!(metadata.workflow_id, "ask");
        assert_same_path(&metadata.target, &root);
        assert!(!metadata.serial);
        assert_eq!(
            metadata.git_delivery,
            Some(TaskDeliveryOptions::task_branch(false))
        );
        assert_eq!(
            metadata
                .input
                .as_ref()
                .map(|input| input.user_prompt.as_str()),
            Some(expected_prompt.as_str())
        );
        let for_each = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"];
        assert_eq!(for_each["item"], json!(item));
        assert_eq!(for_each["item_index"], json!(index));
        assert_eq!(for_each["item_number"], json!(index + 1));
        assert_eq!(for_each["item_count"], json!(3));
        assert_eq!(for_each["source"], json!("literal"));
        assert_eq!(for_each["serial"], json!(false));
        assert!(for_each.get("parallel").is_none());
        assert_eq!(for_each["prompt_template"], json!("Review {{item}}"));
    }
}

#[test]
fn for_each_serial_creates_serial_item_tasks() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt = "/for-each --items [one,two] --do 'Check {{item}}' --serial".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 2);
    let metadata = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .collect::<Vec<_>>();
    assert!(metadata.iter().all(|metadata| metadata.serial));
    assert!(metadata.iter().all(
        |metadata| metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"]["serial"]
            == json!(true)
    ));
}

#[test]
fn for_each_parallel_flag_is_rejected() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt = "/for-each --items [one,two] --do 'Check {{item}}' --parallel".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.active_tasks.is_empty());
    assert!(app.composer.prompt.contains("--parallel"));
}

#[test]
fn for_each_from_prompt_extractor_is_non_serial_and_items_default_parallel() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    render_to_text(&mut app, 140, 30);
    app.composer.prompt = concat!(
        "/for-each --from-prompt 'List doc targets' ",
        "--do 'Document {{item}}'"
    )
    .to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.pending_for_each_extractors.len(), 1);
    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    let extractor = app.active_tasks.values().next().unwrap();
    let extractor_task_id = extractor.task_id.unwrap();
    let extractor_metadata = read_active_task_metadata(extractor);
    assert_eq!(
        extractor_metadata.workflow_id,
        crate::workflows::FOR_EACH_EXTRACTOR_WORKFLOW_ID
    );
    assert!(!extractor_metadata.serial);
    let extractor_for_each = &extractor_metadata
        .input
        .as_ref()
        .unwrap()
        .input
        .as_ref()
        .unwrap()["for_each"];
    assert_eq!(extractor_for_each["serial"], json!(false));
    assert!(extractor_for_each.get("parallel").is_none());
    let store = ArtifactStore::find_from(&app.state_dir, extractor_task_id).unwrap();
    let mut extractor_metadata = store.read_metadata().unwrap();
    extractor_metadata.record_step_execution_start(
        crate::workflows::FOR_EACH_EXTRACTOR_STEP_ID,
        1,
        OffsetDateTime::now_utc(),
    );
    store.replace_metadata(&extractor_metadata).unwrap();
    write_json(
        store.artifact_path(crate::workflows::FOR_EACH_EXTRACTOR_STEP_ID),
        &json!({ "items": ["api", "cli"] }),
    )
    .unwrap();
    store
        .set_task_status(&mut extractor_metadata, TaskStatus::Completed)
        .unwrap();
    super::super::scheduler::remove_tui_launch_manifest(store.root()).unwrap();
    app.refresh_tasks();
    app.active_tasks.clear();

    app.handle_for_each_terminal_run(extractor_task_id, TaskStatus::Completed)
        .unwrap();

    assert!(app.pending_for_each_extractors.is_empty());
    assert_eq!(app.active_tasks.len(), 2);
    let metadata = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .collect::<Vec<_>>();
    assert!(metadata.iter().all(|metadata| !metadata.serial));
    assert_eq!(
        metadata
            .iter()
            .map(|metadata| metadata.input.as_ref().unwrap().user_prompt.as_str())
            .collect::<Vec<_>>(),
        vec!["Document api", "Document cli"]
    );
    for metadata in &metadata {
        let for_each = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["for_each"];
        assert_eq!(for_each["source"], json!("from_prompt"));
        assert_eq!(for_each["source_prompt"], json!("List doc targets"));
        assert_eq!(for_each["serial"], json!(false));
        assert!(for_each.get("parallel").is_none());
    }
}

#[test]
fn composer_for_each_prompt_does_not_highlight_removed_parallel_flag() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt = "/for-each --items [a,b] --do 'Do {{item}}' --parallel".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;

    let buffer = render_to_buffer(&mut app, 120, 24);
    let parallel = composer_prompt_text_position(&buffer, &app, "--parallel");

    assert_eq!(buffer[parallel].fg, Color::Reset);
}

#[tokio::test]
async fn live_automation_ask_click_during_concurrent_execution() {
    use crate::harness_adapters::{HarnessAdapter, HarnessRequest, HarnessResponse};
    struct Paused {
        barrier: tokio::sync::Barrier,
        fake: FakeHarnessAdapter,
    }
    #[async_trait::async_trait]
    impl HarnessAdapter for Paused {
        async fn execute(&self, request: HarnessRequest) -> anyhow::Result<HarnessResponse> {
            self.barrier.wait().await;
            self.barrier.wait().await;
            self.fake.execute(request).await
        }
    }

    let (_workspace, root) = temp_root();
    let mut app = test_app(root);
    app.composer.workflow_id = "ask".into();
    let (_first, first) = temp_git_root();
    let (_second, second) = temp_git_root();
    let adapter = Arc::new(Paused {
        barrier: tokio::sync::Barrier::new(3),
        fake: FakeHarnessAdapter::with_actions([(
            "ask".into(),
            (0..4).map(|_| FakeAction::text("Answer".into())).collect(),
        )]),
    });
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, adapter.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters);
    for expected in [TaskStatus::WaitingForUser, TaskStatus::Completed] {
        let control = TaskControl {
            live_automation: Some(app.live_automation.subscribe()),
            ..Default::default()
        };
        let prepare = |target: &Utf8Path| {
            let input = WorkflowInput {
                user_prompt: "Inspect".into(),
                target: target.to_owned(),
                input: None,
                image_attachments: vec![],
            };
            runner
                .prepare_start_with_options(
                    "ask",
                    input,
                    1,
                    TaskOptions::default().with_step_automation_overrides([(
                        "ask".into(),
                        control.live_automation.as_ref().unwrap().borrow()["ask"]["ask"],
                    )]),
                )
                .unwrap()
                .task_id
        };
        let a = prepare(&first);
        let b = prepare(&second);
        let store = ArtifactStore::open(&first, a).unwrap();
        let before = store.read_metadata().unwrap().runtime_options;
        let (left, right, ()) = tokio::join!(
            runner.start_prepared(&first, a, control.clone()),
            runner.start_prepared(&second, b, control.clone()),
            async {
                adapter.barrier.wait().await;
                click_live_icon(&mut app, "ask");
                adapter.barrier.wait().await;
            }
        );
        assert_eq!(left.unwrap().status, expected);
        assert_eq!(right.unwrap().status, expected);
        assert_eq!(store.read_metadata().unwrap().runtime_options, before);
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .contains("future checks")
        );
    }
}

#[tokio::test]
async fn concurrent_codex_chats_keep_private_workers_and_allow_limits() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut starts = Vec::new();
    for prompt in ["first", "second"] {
        app.open_native_chat(
            InteractiveHarness::Codex,
            codex_launch_options(prompt),
            &tx,
            None,
        );
        // Withhold the persistence acknowledgement while the turn owns its worker.
        loop {
            let message = receive_tui_message(&mut rx).await;
            if matches!(
                message,
                TuiMessage::Session(TuiSessionMessage::CodexEvent {
                    event: CodexSessionEvent::Started { .. },
                    ..
                })
            ) {
                starts.push((app.active_pane_tab_id().unwrap(), message));
                break;
            }
            app.handle_tui_message_with_sender(message, &tx);
        }
    }
    let refresh = refresh_harness_limits(root.clone(), true).await;
    assert!(matches!(
        refresh.entries.unwrap()[0].status,
        HarnessLimitStatus::CodexUsage(..)
    ));
    let (second, started) = starts.pop().unwrap();
    let (first, held) = starts.pop().unwrap();
    assert_ne!(first, second);
    app.handle_tui_message_with_sender(started, &tx);
    while codex_session_tab_ref(&app, second).status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(codex_session_tab_ref(&app, first).status.is_running());
    app.close_tab_by_id(second);
    assert!(app.tab_by_id(second).is_none());
    app.handle_tui_message_with_sender(held, &tx);
    while codex_session_tab_ref(&app, first).status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let requests = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    assert_eq!(requests.matches("turn/start").count(), 2);
}

mod planning {
    use super::*;
    use crate::harness_adapters::{HarnessAdapter, HarnessRequest, HarnessResponse};
    use StepAutomationMode::{Automatic, Manual};
    use std::collections::HashMap;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    const FLOW: &str = "plan_implement_review";
    const CALLS: [&str; 4] = ["plan", "plan_difficulty", "replan", "implement"];

    struct Arrival {
        root: Utf8PathBuf,
        step: String,
        release: oneshot::Sender<()>,
    }

    struct PlanningAdapter(mpsc::UnboundedSender<Arrival>);

    #[async_trait::async_trait]
    impl HarnessAdapter for PlanningAdapter {
        async fn execute(&self, request: HarnessRequest) -> anyhow::Result<HarnessResponse> {
            let root = request.execution.workspace.catalog_root.clone().unwrap();
            let step = request.step_id.clone();
            let revision = markdown(&root, "replan");
            let action = match step.as_str() {
                "plan" => FakeAction::text(markdown(&root, "plan")),
                "plan_difficulty" => {
                    FakeAction::json(json!({"difficulty":7,"architectural_interactions":2,
                    "implementation_complexity":2,"defect_risk":1,"verification_difficulty":1,
                    "material_risks":[],"reason":"Edit a file. Verify it."}))
                }
                "replan" => FakeAction::text(revision),
                "implement" => {
                    anyhow::ensure!(
                        request.prompt.contains(&revision),
                        "missing revision in Implement"
                    );
                    FakeAction::json(
                        json!({"changed_files":[],"summary":"Already done","validation_summary":"Checked","patch_artifact":null,"file_line_stats":null}),
                    )
                }
                _ => anyhow::bail!("unexpected {step}"),
            };
            let (release, wait) = oneshot::channel();
            self.0
                .send(Arrival {
                    root,
                    step: step.clone(),
                    release,
                })
                .map_err(|_| anyhow::anyhow!("fixture closed"))?;
            wait.await?;
            FakeHarnessAdapter::with_actions([(step, vec![action])])
                .execute(request)
                .await
        }
    }

    fn markdown(root: &Utf8Path, step: &str) -> String {
        let version = if step == "plan" {
            "Original"
        } else {
            "Revised"
        };
        format!("{version} proposal {}", root.file_name().unwrap())
    }

    struct Run {
        _temp: TempDir,
        root: Utf8PathBuf,
        id: Uuid,
        store: ArtifactStore,
        saved: Option<TaskOptions>,
    }

    struct Workspace {
        app: TuiApp,
        tx: mpsc::UnboundedSender<TuiMessage>,
        rx: mpsc::UnboundedReceiver<TuiMessage>,
        logs: mpsc::UnboundedSender<TaskEvent>,
        arrivals: mpsc::UnboundedReceiver<Arrival>,
        calls: HashMap<Utf8PathBuf, Vec<String>>,
        // Dropping the senders also unblocks adapters if an assertion fails.
        paused: HashMap<Utf8PathBuf, oneshot::Sender<()>>,
    }

    impl Workspace {
        fn new(root: Utf8PathBuf) -> Self {
            write_forgra_config(&root, r#"{"replan":{"minimum_difficulty":"high"}}"#);
            let mut app = test_app(root);
            app.forgra_config.replan.minimum_difficulty =
                crate::harness_config::RefactorMinimum::High;
            let (tx, rx) = mpsc::unbounded_channel();
            let (sender, arrivals) = mpsc::unbounded_channel();
            let mut adapters = HarnessAdapterMap::new();
            adapters.insert(HarnessKind::Codex, Arc::new(PlanningAdapter(sender)));
            app.scheduler_adapters = Some(adapters);
            app.max_active_tasks = 4;
            Self {
                app,
                tx,
                rx,
                logs: mpsc::unbounded_channel().0,
                arrivals,
                calls: HashMap::new(),
                paused: HashMap::new(),
            }
        }

        fn launch(&mut self, mode: TaskAutomationMode) -> Run {
            let (temp, root) = temp_git_root();
            crate::harness_config::update_replan_minimum(
                &root,
                crate::harness_config::RefactorMinimum::High,
            )
            .unwrap();
            let label = format!("case-{}", self.calls.len());
            let modes = self.app.live_automation.borrow()[FLOW].clone();
            let options = TaskOptions::default()
                .with_labels([label.clone()])
                .with_automation(mode)
                .with_step_automation_overrides(
                    ["plan", "replan"].map(|id| (id.to_owned(), modes[id])),
                );
            self.app.launch_start_run(
                FLOW.into(),
                WorkflowInput {
                    user_prompt: label.clone(),
                    target: root.clone(),
                    input: None,
                    image_attachments: vec![],
                },
                None,
                options,
                &self.tx,
                &self.logs,
            );
            assert!(
                self.app.error_message.is_none(),
                "{:?}",
                self.app.error_message
            );
            let active = self
                .app
                .active_tasks
                .values()
                .find(|a| a.prompt.as_ref() == Some(&label))
                .unwrap();
            let id = active.task_id.unwrap();
            let store = ArtifactStore::find_from(&self.app.state_dir, id).unwrap();
            let saved = store.read_metadata().unwrap().runtime_options;
            let options = saved.as_ref().unwrap();
            assert_eq!(options.labels(), [label]);
            assert_eq!(options.automation(), mode);
            for step in ["plan", "replan"] {
                assert_eq!(options.step_automation_override(step), Some(modes[step]));
            }
            self.calls.insert(root.clone(), vec![]);
            Run {
                _temp: temp,
                root,
                id,
                store,
                saved,
            }
        }

        fn click(&mut self, id: &str) {
            let mut expected = self.app.live_automation.borrow().clone();
            let modes = expected.get_mut(FLOW).unwrap();
            modes.insert(
                id.into(),
                if modes[id] == Manual {
                    Automatic
                } else {
                    Manual
                },
            );
            click_live_icon(&mut self.app, id);
            let graph = self.app.workflow_graph_for_id(FLOW).unwrap();
            for step in ["plan", "replan"] {
                assert_eq!(
                    self.app
                        .effective_workflow_step_automation(FLOW, graph.step(step).unwrap()),
                    modes[step]
                );
                let value = workflow_step_automation_override(&self.app, FLOW, step);
                assert_eq!(
                    value,
                    (step == "replan" || modes[step] == Automatic).then_some(modes[step])
                );
            }
            assert_eq!(*self.app.live_automation.borrow(), expected);
        }

        fn draft(&mut self) {
            self.app.composer.prompt = "unfinished draft".into();
            self.app.composer.cursor = self.app.composer.prompt.len();
            self.app.focus_pane = FocusPane::Composer;
        }

        async fn advance(&mut self, runs: &[&Run], pause: Option<&str>) {
            let mut pending = runs
                .iter()
                .map(|r| (r.id, &r.root))
                .collect::<HashMap<_, _>>();
            let result = tokio::time::timeout(std::time::Duration::from_secs(45), async {
                while !pending.is_empty() {
                    tokio::select! {
                        Some(arrival) = self.arrivals.recv() => {
                            let calls = self.calls.get_mut(&arrival.root).unwrap();
                            assert_eq!(arrival.step, CALLS[calls.len()]);
                            calls.push(arrival.step.clone());
                            if Some(arrival.step.as_str()) == pause {
                                let id = runs.iter().find(|r| r.root == arrival.root).unwrap().id;
                                assert!(pending.remove(&id).is_some());
                                assert!(self.paused.insert(arrival.root, arrival.release).is_none());
                            } else {
                                assert!(matches!(arrival.step.as_str(), "plan" | "implement"),
                                    "unexpected {}", arrival.step);
                                arrival.release.send(()).unwrap();
                            }
                        }
                        Some(message) = self.rx.recv() => {
                            if let TuiMessage::Task(TuiTaskMessage::Finished { result, .. }) = &message {
                                let outcome = result.as_ref().unwrap();
                                assert!(pause.is_none(), "early finish {outcome:?}, calls {:?}", self.calls);
                                assert!(pending.remove(&outcome.task_id).is_some());
                            }
                            self.app.handle_tui_message_with_sender(message, &self.tx);
                        }
                    }
                }
            }).await;
            assert!(
                result.is_ok(),
                "waiting {pause:?} for {pending:?}, calls {:?}, error {:?}",
                self.calls,
                self.app.error_message
            );
            while let Ok(message) = self.rx.try_recv() {
                self.app.handle_tui_message_with_sender(message, &self.tx);
            }
            self.app.refresh_tasks();
            if let Some(step) = pause {
                assert!(self.app.live_automation.receiver_count() >= self.paused.len());
                for run in runs {
                    self.frame(
                        run,
                        TaskStatus::Running,
                        if step == "plan_difficulty" {
                            "plan"
                        } else {
                            "replan"
                        },
                    );
                }
            }
        }

        fn release(&mut self, run: &Run) {
            self.paused.remove(&run.root).unwrap().send(()).unwrap();
        }

        fn frame(
            &mut self,
            run: &Run,
            status: TaskStatus,
            step: &str,
        ) -> (TaskCardSelection, String) {
            reset_projection_load_counts();
            let _guard = crate::tui::guarded_fs::forbid_io();
            let app = &mut self.app;
            for width in [200, 200, 158] {
                render_to_text(app, width, 54);
            }
            let buffer = render_to_buffer(app, 200, 54);
            let text = buffer_to_text(&buffer);
            let metadata = &app
                .recent_tasks
                .iter()
                .find(|t| t.metadata.id == run.id)
                .unwrap()
                .metadata;
            assert_eq!(metadata.status, status);
            assert_eq!(metadata.runtime_options, run.saved);
            let selection = app
                .active_task_key_for_task_id(run.id)
                .map_or(TaskCardSelection::Recent(run.id), TaskCardSelection::Active);
            let card = app
                .dashboard_cards()
                .into_iter()
                .find(|c| c.selection == selection)
                .unwrap();
            if status == TaskStatus::Running {
                assert!(matches!(selection, TaskCardSelection::Active(_)));
                assert!(metadata.steps.iter().all(|s| s.pending_question.is_none()));
            }
            let waiting = status == TaskStatus::WaitingForUser;
            let visible = app.visible_dashboard_user_question_dialog_owner() == Some(selection);
            assert_eq!(
                card.status,
                match status {
                    TaskStatus::Running => "RUNNING",
                    TaskStatus::WaitingForUser => "WAITING-FOR-USER",
                    _ => "COMPLETED",
                }
            );
            if !visible {
                let tokens = app
                    .layout
                    .main_content_hits
                    .iter()
                    .filter(|hit| {
                        matches!(
                            hit.kind,
                            MainContentHitKind::DashboardStepOutput { selection: owner, .. }
                                if owner == selection
                        )
                    })
                    .map(|hit| buffer_area_text(&buffer, hit.area))
                    .collect::<Vec<_>>();
                assert_eq!(
                    tokens.iter().any(|s| s.ends_with(" replan")),
                    step != "plan",
                    "{tokens:?}"
                );
                if waiting {
                    assert!(
                        tokens
                            .iter()
                            .any(|s| s.starts_with('?') && s.ends_with(step)),
                        "{tokens:?}"
                    );
                }
            }
            if waiting {
                assert_eq!(
                    metadata.step(step).unwrap().status,
                    StepStatus::WaitingForUser
                );
            }
            assert_eq!(
                dashboard_action_hit_exists(app, selection, DashboardCardAction::Resume),
                waiting && !visible
            );
            assert_eq!(projection_load_count(), 0);
            assert_eq!(dashboard_audit_load_count(), 0);
            (selection, text)
        }

        fn checkpoint(&mut self, run: &Run, step: &str) -> serde_json::Value {
            self.frame(run, TaskStatus::WaitingForUser, step);
            assert_eq!(self.app.live_automation.receiver_count(), 0);
            assert!(
                self.app
                    .active_tasks
                    .values()
                    .filter(|a| a.task_id == Some(run.id))
                    .all(|a| a.worker_exited)
            );
            let m = run.store.read_metadata().unwrap();
            assert_eq!(m.id, run.id);
            assert_eq!(m.runtime_options, run.saved);
            assert_eq!(m.status, TaskStatus::WaitingForUser);
            let s = m.step(step).unwrap();
            assert_eq!(s.status, StepStatus::WaitingForUser);
            assert_eq!(
                m.steps
                    .iter()
                    .filter(|s| s.pending_question.is_some())
                    .count(),
                1
            );
            let q = crate::user_questions::read_queued_user_question(&run.store, step).unwrap();
            assert_eq!(q.task_id, run.id);
            assert_eq!(q.step_id, step);
            assert_eq!(
                q.presentation,
                UserQuestionPresentation::PlanApproval {
                    plan_step: step.into()
                }
            );
            let path = s.pending_question.as_ref().unwrap();
            let artifact = s.artifact.as_ref().unwrap();
            let execution = m.latest_step_execution(step).unwrap();
            if step == "plan" {
                assert!(m.step("replan").is_none());
            } else {
                assert_eq!(m.step("plan").unwrap().status, StepStatus::Completed);
            }
            let prefix = format!("{}/", execution.execution_dir);
            assert!(path.starts_with(&prefix) && artifact.starts_with(&prefix));
            let body = run.store.read_markdown_artifact(step).unwrap();
            assert_eq!(body, markdown(&run.root, step));
            let count = if step == "plan" { 2 } else { 3 };
            assert_eq!(self.calls[&run.root], CALLS[..count]);
            assert_eq!(m.step_executions.len(), count - 1);
            assert!(self.arrivals.is_empty());
            json!([
                m.id,
                step,
                q.presentation,
                execution.sequence,
                path,
                fs::read(run.store.root().join(path)).unwrap(),
                artifact,
                body,
                m.step_executions
            ])
        }

        fn enter(&mut self) {
            self.app
                .handle_key(
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    &self.tx,
                    &self.logs,
                )
                .unwrap();
        }

        fn approve(&mut self, run: &Run, step: &str, changes: &[&str], restart: bool) {
            let snapshot = self.checkpoint(run, step);
            let notice = self.app.modal_dialog_notice().unwrap().label();
            assert_eq!(
                self.app.visible_dashboard_user_question_dialog_owner(),
                None
            );
            if self.calls.len() == 1 || step == "replan" {
                assert_eq!(notice, "Approval waiting");
            } else {
                assert_eq!(notice, "3 dialogs waiting");
            }
            for id in changes {
                self.click(id);
                assert_eq!(self.checkpoint(run, step), snapshot);
                self.app.refresh_tasks();
                assert_eq!(self.checkpoint(run, step), snapshot);
            }
            if restart {
                let modes = self.app.live_automation.borrow().clone();
                drop(self.app.workspace_owner.take());
                let mut app = test_app(self.app.base_dir.clone());
                app.scheduler_adapters = self.app.scheduler_adapters.clone();
                self.app = app;
                self.draft();
                assert_eq!(*self.app.live_automation.borrow(), modes);
                assert_eq!(self.checkpoint(run, step), snapshot);
            }
            let (owner, _) = self.frame(run, TaskStatus::WaitingForUser, step);
            // Keep this card in the viewport when the click helper resizes to 120x40.
            self.app.selected_task_card = Some(owner);
            click_dashboard_resume(&mut self.app, owner, &self.tx, &self.logs);
            let (_, text) = self.frame(run, TaskStatus::WaitingForUser, step);
            assert!(text.contains(&markdown(&run.root, step)), "{text}");
            let (title, action) = if step == "plan" {
                ("┌Plan", "Continue to Replan")
            } else {
                ("┌Replan─", "Continue")
            };
            assert!(
                text.contains(title) && text.contains(&format!("[ {action} ]")),
                "{text}"
            );
            assert_eq!(self.checkpoint(run, step), snapshot);
            for other in self.app.recent_tasks.iter().filter(|t| {
                t.metadata.id != run.id && t.metadata.status == TaskStatus::WaitingForUser
            }) {
                let id = other.metadata.id;
                let selection = self
                    .app
                    .active_task_key_for_task_id(id)
                    .map_or(TaskCardSelection::Recent(id), TaskCardSelection::Active);
                assert!(dashboard_action_hit_exists(
                    &self.app,
                    selection,
                    DashboardCardAction::Resume
                ));
            }
            let m = run.store.read_metadata().unwrap();
            let s = m.step(step).unwrap();
            if restart {
                let artifact = run.store.root().join(s.artifact.as_ref().unwrap());
                let bytes = fs::read(&artifact).unwrap();
                fs::write(&artifact, "stale").unwrap();
                reset_projection_load_counts();
                self.enter();
                assert!(
                    self.app
                        .status_message
                        .as_deref()
                        .unwrap()
                        .contains("question changed")
                );
                assert!(projection_load_count() > 0);
                assert_eq!(self.app.live_automation.receiver_count(), 0);
                assert!(self.arrivals.is_empty());
                let rejected = run.store.read_metadata().unwrap();
                assert_eq!(rejected.status, TaskStatus::WaitingForUser);
                assert_eq!(rejected.step_executions, m.step_executions);
                assert_eq!(
                    rejected.step(step).unwrap().pending_question,
                    s.pending_question
                );
                fs::write(artifact, bytes).unwrap();
                self.app.refresh_tasks();
                assert_eq!(self.checkpoint(run, step), snapshot);
            }
            let history = run.store.root().join(s.pending_question.as_ref().unwrap());
            let bytes = fs::read(&history).unwrap();
            self.enter();
            assert_eq!(fs::read(history).unwrap(), bytes);
            assert!(
                run.store
                    .read_metadata()
                    .unwrap()
                    .step(step)
                    .unwrap()
                    .pending_question
                    .is_none()
            );
            assert_eq!(self.app.live_automation.receiver_count(), 1);
            assert_eq!(
                self.app
                    .active_tasks
                    .values()
                    .filter(|a| a.task_id == Some(run.id) && !a.worker_exited)
                    .count(),
                1
            );
            self.draft();
        }

        fn finish(&mut self, run: &Run, explicit: bool, revised: bool, automatic: bool) {
            assert_eq!(self.app.live_automation.receiver_count(), 0);
            let status = if automatic {
                TaskStatus::Completed
            } else {
                TaskStatus::WaitingForUser
            };
            self.frame(run, status, "implement");
            let m = run.store.read_metadata().unwrap();
            assert_eq!(m.status, status);
            assert_eq!(m.runtime_options, run.saved);
            assert_eq!(
                m.step("implement").unwrap().pending_question.is_some(),
                !automatic
            );
            assert_eq!(self.calls[&run.root], CALLS);
            assert_eq!(
                m.step_executions
                    .iter()
                    .map(|e| e.step_id.as_str())
                    .collect::<Vec<_>>(),
                ["plan", "replan", "implement"]
            );
            for (execution, expected) in m
                .step_executions
                .iter()
                .zip([explicit, revised, !automatic])
            {
                let dir = run.store.root().join(&execution.execution_dir);
                assert_eq!(
                    dir.join("question-0001.json").exists(),
                    expected,
                    "{}",
                    execution.step_id
                );
                assert!(!dir.join("question-0002.json").exists());
            }
            let retry = &m.step("replan").unwrap().retry_state;
            assert_eq!(retry.original_plan, Some(m.step_executions[0].sequence));
            assert_eq!(retry.original_plan_approved, explicit);
            for id in ["plan", "replan"] {
                assert!(m.step(id).unwrap().pending_question.is_none());
                assert_eq!(m.step(id).unwrap().status, StepStatus::Completed);
            }
            assert_eq!(m.effective_artifact_id("plan"), "replan");
            assert_eq!(
                run.store
                    .read_markdown_artifact(m.effective_artifact_id("plan"))
                    .unwrap(),
                markdown(&run.root, "replan")
            );
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Case {
        AutoPlan,
        ManualPlan,
        ManualReplan,
        AutoReplan,
        FailedSave,
        Restart,
        ForceManual,
        ForceAuto,
    }

    async fn exercise(case: Case) {
        use Case::*;
        let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("default");
        let (_temp, root) = temp_root();
        let mut w = Workspace::new(root.clone());
        if matches!(case, ManualPlan | ManualReplan | ForceAuto) {
            w.click("plan");
        }
        if matches!(case, ManualReplan | ForceAuto) {
            w.click("replan");
        }
        let mode = match case {
            ForceManual => TaskAutomationMode::Manual,
            ForceAuto => TaskAutomationMode::Automatic,
            _ => TaskAutomationMode::Default,
        };
        let run = w.launch(mode);
        w.draft();
        w.advance(&[&run], Some("plan_difficulty")).await;
        if matches!(case, AutoPlan | ManualPlan | ForceManual | ForceAuto) {
            w.click("plan");
            w.frame(&run, TaskStatus::Running, "plan");
        }
        if matches!(case, ForceManual | ForceAuto) {
            w.click("replan");
            w.frame(&run, TaskStatus::Running, "plan");
        }
        w.release(&run);
        let explicit = matches!(
            case,
            ManualPlan | AutoReplan | FailedSave | Restart | ForceManual
        );
        if explicit {
            w.advance(&[&run], None).await;
            let changes: &[&str] = if case == Restart {
                &["plan", "replan"]
            } else {
                &[]
            };
            w.approve(&run, "plan", changes, case == Restart);
        }
        w.advance(&[&run], Some("replan")).await;
        let saved = run.store.read_metadata().unwrap();
        let retry = &saved.step("replan").unwrap().retry_state;
        assert_eq!(
            retry.original_plan,
            Some(saved.latest_step_execution("plan").unwrap().sequence)
        );
        assert_eq!(retry.original_plan_approved, explicit);
        if case == FailedSave {
            let path = tui_config_path(&root);
            crate::tui::config::save_tui_workflow_overrides_config(
                &root,
                &w.app.workflow_overrides,
            )
            .unwrap();
            let before = fs::read(&path).unwrap();
            let target = path.clone();
            let _fault = set_before_persist_fault_hook(move |candidate| {
                if candidate == target.as_std_path() {
                    anyhow::bail!("injected Replan save failure");
                }
                Ok(())
            });
            w.click("replan");
            assert!(
                w.app
                    .config_warning
                    .as_deref()
                    .unwrap()
                    .contains("injected Replan save failure")
            );
            assert_eq!(fs::read(path).unwrap(), before);
        } else if matches!(case, ManualReplan | AutoReplan) {
            w.click("replan");
        }
        w.frame(&run, TaskStatus::Running, "replan");
        w.release(&run);
        w.advance(&[&run], None).await;
        let revised = matches!(case, AutoPlan | ManualPlan | ManualReplan | ForceManual);
        if revised {
            let changes: &[&str] = if case == AutoPlan {
                &["replan", "plan"]
            } else {
                &[]
            };
            w.approve(&run, "replan", changes, false);
            w.advance(&[&run], None).await;
        }
        w.finish(&run, explicit, revised, case == ForceAuto);
        if matches!(case, ForceManual | ForceAuto) {
            let expected = if case == ForceManual {
                Automatic
            } else {
                Manual
            };
            for id in ["plan", "replan"] {
                assert_eq!(w.app.live_automation.borrow()[FLOW][id], expected);
            }
        }
    }

    #[tokio::test]
    async fn live_automation_planning_auto_plan_pending_revision() {
        exercise(Case::AutoPlan).await;
    }

    #[tokio::test]
    async fn live_automation_planning_manual_plan() {
        exercise(Case::ManualPlan).await;
    }

    #[tokio::test]
    async fn live_automation_planning_manual_replan() {
        exercise(Case::ManualReplan).await;
    }

    #[tokio::test]
    async fn live_automation_planning_auto_replan_after_resume() {
        exercise(Case::AutoReplan).await;
    }

    #[tokio::test]
    async fn live_automation_planning_failed_save() {
        exercise(Case::FailedSave).await;
    }

    #[tokio::test]
    async fn live_automation_planning_pending_plan_restart_and_stale_answer() {
        exercise(Case::Restart).await;
    }

    #[tokio::test]
    async fn live_automation_planning_task_manual() {
        exercise(Case::ForceManual).await;
    }

    #[tokio::test]
    async fn live_automation_planning_task_automatic() {
        exercise(Case::ForceAuto).await;
    }

    #[tokio::test]
    async fn live_automation_planning_concurrent_targets() {
        let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("default");
        let (_temp, root) = temp_root();
        let mut w = Workspace::new(root);
        w.app.set_side_panel_visible(false);
        let a = w.launch(TaskAutomationMode::Default);
        let b = w.launch(TaskAutomationMode::Default);
        let manual = w.launch(TaskAutomationMode::Manual);
        w.draft();
        w.advance(&[&a, &b, &manual], Some("plan_difficulty")).await;
        w.click("plan");
        for run in [&a, &b, &manual] {
            w.frame(run, TaskStatus::Running, "plan");
        }
        w.release(&a);
        w.release(&b);
        w.advance(&[&a, &b], Some("replan")).await;
        w.click("replan");
        for run in [&a, &b] {
            w.frame(run, TaskStatus::Running, "replan");
            w.release(run);
        }
        w.release(&manual);
        w.advance(&[&a, &b, &manual], None).await;
        w.finish(&a, false, false, false);
        w.finish(&b, false, false, false);
        let pending_implement = |run: &Run| {
            let metadata = run.store.read_metadata().unwrap();
            let step = metadata.step("implement").unwrap();
            let path = step.pending_question.as_ref().unwrap();
            let question =
                crate::user_questions::read_queued_user_question(&run.store, "implement").unwrap();
            assert_eq!(question.task_id, run.id);
            assert_eq!(question.step_id, "implement");
            (
                path.clone(),
                fs::read(run.store.root().join(path)).unwrap(),
                metadata.step_executions,
            )
        };
        let unchanged = [&a, &b].map(pending_implement);
        w.approve(&manual, "plan", &[], false);
        w.advance(&[&manual], Some("replan")).await;
        assert_eq!([&a, &b].map(pending_implement), unchanged);
        // Resume reveals pending dialogs as a group. Defer the two Implement prompts.
        for _ in 0..2 {
            if w.app
                .visible_dashboard_user_question_dialog_owner()
                .is_some()
            {
                w.app
                    .handle_key(
                        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                        &w.tx,
                        &w.logs,
                    )
                    .unwrap();
                w.frame(&manual, TaskStatus::Running, "replan");
            }
        }
        w.release(&manual);
        w.advance(&[&manual], None).await;
        w.approve(&manual, "replan", &[], false);
        w.advance(&[&manual], None).await;
        w.finish(&manual, true, true, false);
        assert_eq!([&a, &b].map(pending_implement), unchanged);
        w.finish(&a, false, false, false);
        w.finish(&b, false, false, false);
    }
}
