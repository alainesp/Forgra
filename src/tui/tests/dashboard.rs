use super::*;

#[tokio::test]
async fn charts_waits_for_the_initial_dashboard_snapshot() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.open_core_tab(MainView::Charts);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let generation = app.task_dashboard_projection.begin_refresh().unwrap();
    assert_eq!(generation, 0);
    app.service_charts(&tx);
    assert!(!app.chart_loading);
    assert!(app.charts.cached_aggregation().is_none());

    let task = dashboard_recent_task(&root, "restored", TaskStatus::Completed);
    let id = task.metadata.id;
    app.handle_projection_message(
        TuiProjectionMessage::TaskDashboard {
            generation,
            result: Ok(Box::new(TaskDashboardSnapshot {
                tasks: vec![task],
                ..Default::default()
            })),
        },
        None,
    );
    app.service_charts(&tx);
    assert!(app.chart_loading);
    app.handle_tui_message(rx.recv().await.unwrap());
    assert_eq!(app.chart_generation, Some(0));
    assert_eq!(
        app.charts.cached_aggregation().unwrap().tasks[0].task_id,
        id
    );
}

#[test]
fn archived_tasks_age_by_metadata_updated_at_only() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let old = now - time::Duration::hours(24);
    let recent = now - time::Duration::minutes(30);

    let mut run = dashboard_recent_task(&root, "recently updated old work", TaskStatus::Completed);
    run.metadata.created_at = old;
    run.metadata.updated_at = recent;
    run.metadata.steps[0].started_at = Some(old);
    run.metadata.steps[0].completed_at = Some(old);
    write_dashboard_final_patch(&run);
    mark_recent_task_committed(&mut run);
    run.metadata.git_commit.as_mut().unwrap().committed_at = old;
    let task_id = run.metadata.id;
    app.recent_tasks = vec![run];

    assert!(dashboard_card_recent_ids(&app.dashboard_cards()).contains(&task_id));
    assert!(!dashboard_card_recent_ids(&app.archived_task_cards()).contains(&task_id));
}

#[test]
fn ordinary_character_input_and_dashboard_redraw_do_not_cross_projection_loaders() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (app_tx, log_tx) = test_channels();
    let tasks = (0..4)
        .map(|_| seed_detached_active_task(&mut app, &root, "test"))
        .collect::<Vec<_>>();
    app.refresh_tasks();
    app.open_task_tab(tasks[0].1);
    app.open_core_tab(MainView::Dashboard);
    app.focus_pane = FocusPane::Composer;
    app.runtime_tx = Some(app_tx.clone());
    app.cached_skill_names = vec!["cached-skill".into()];
    reset_projection_load_counts();
    let guard = super::super::guarded_fs::forbid_io();
    for (key, id) in tasks {
        app.try_start_queued_tasks(&app_tx);
        send_step_started(&mut app, key, id);
        app.handle_task_event(
            key,
            TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                    step_id: "step".into(),
                    event: TranscriptEvent::agent("streaming".to_owned()),
                },
            ),
        );
        let _ = app.next_animation_redraw_at(Instant::now());
        let _ = capture_tui_state(&app);
    }
    assert_eq!(
        app.workflow_skill_entries("implement")
            .last()
            .unwrap()
            .label,
        "cached-skill"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_buffer(&mut app, 100, 24);

    assert_eq!(projection_load_count(), 0);
    drop(guard);
    let run = waiting_question_task_with_id(
        &root,
        None,
        "test",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    app.refresh_tasks();
    reset_projection_load_counts();
    let _guard = super::super::guarded_fs::forbid_io();
    assert!(app.pending_workflow_prompt(run.metadata.id).is_some());
    let _ = render_to_buffer(&mut app, 140, 48);
    let _ = capture_tui_state(&app);
    assert_eq!(projection_load_count(), 0);
    assert_eq!(dashboard_audit_load_count(), 0);
}

#[test]
fn command_palette_search_reads_projected_task_titles_without_disk_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (app_tx, log_tx) = test_channels();
    let run = dashboard_recent_task(&root, "original prompt", TaskStatus::Completed);
    let task_id = run.metadata.id;
    app.recent_tasks = vec![run];
    app.dashboard_task_projections.insert(
        task_id,
        DashboardTaskProjection {
            artifact_title: Some("Projected Plan Headline".to_owned()),
            ..Default::default()
        },
    );
    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });

    let _guard = super::super::guarded_fs::forbid_io();
    for ch in "projected".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    let entries = app.palette_entries("projected");
    assert!(
        entries
            .iter()
            .any(|entry| entry.label.contains("Projected Plan Headline")),
        "expected projected title in palette entries: {entries:?}"
    );
    let _ = render_to_buffer(&mut app, 120, 32);
}

#[test]
fn passive_tui_loads_backlog_items_at_startup() {
    let (_temp, root) = temp_root();
    let _owner = TuiApp::new(root.clone()).unwrap();
    assert!(_owner.owns_workspace());

    let created = crate::tui::add_backlog_item(
        &root,
        "Backlog visible to passive TUI".to_owned(),
        "plan_implement_review".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();

    let passive = TuiApp::new(root).unwrap();
    assert!(!passive.owns_workspace());
    assert!(
        passive
            .backlog_items
            .iter()
            .any(|item| item.id == created.id),
        "passive TUI startup must still populate backlog items"
    );
}

#[test]
fn active_semantic_transcript_cache_animates_spinner_without_rebuilding() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (key, id) = seed_detached_active_task(&mut app, &root, "test");
    app.active_tasks.get_mut(&key).unwrap().phase = crate::tui::ActiveTaskPhase::Running;
    app.refresh_tasks();
    app.open_active_task_tab();
    send_step_started(&mut app, key, id);
    app.handle_task_event(
        key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "step".into(),
                event: TranscriptEvent::tool_output(
                    Some("item/commandExecution/outputDelta".to_owned()),
                    Some("command".to_owned()),
                    "running...",
                )
                .with_command(Some("cargo check".to_owned())),
            },
        ),
    );

    let _ = render_to_buffer(&mut app, 120, 32);
    let first_rebuilds = {
        let cache = app
            .active_tasks
            .get(&key)
            .unwrap()
            .semantic_transcript
            .render_cache
            .as_ref()
            .expect("semantic transcript cache populated");
        assert!(cache.has_running_commands);
        cache.rebuild_count
    };
    assert_eq!(first_rebuilds, 1);

    // Simulate an animation frame advance without new transcript events.
    {
        let cache = app
            .active_tasks
            .get_mut(&key)
            .unwrap()
            .semantic_transcript
            .render_cache
            .as_mut()
            .unwrap();
        let next_frame = cache.key.animation_frame.unwrap_or(0).wrapping_add(1);
        cache.key.animation_frame = Some(next_frame);
    }

    let _ = render_to_buffer(&mut app, 120, 32);
    let second_rebuilds = app
        .active_tasks
        .get(&key)
        .unwrap()
        .semantic_transcript
        .render_cache
        .as_ref()
        .expect("semantic transcript cache hit")
        .rebuild_count;
    assert_eq!(
        second_rebuilds, 1,
        "4 Hz spinner ticks must patch headers in place without rebuilding transcript cache"
    );
}

#[test]
fn background_task_finish_and_waiting_preserve_unrelated_dashboard_selection_and_scroll() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    // Create several recent tasks on disk so refresh_tasks() retains them, and select a card
    // far down the grid so dashboard_scroll > 0.
    let mut recent = Vec::new();
    for i in 0..8 {
        let run = dashboard_recent_task(&root, &format!("recent task {i}"), TaskStatus::Completed);
        fs::create_dir_all(&run.task_dir).unwrap();
        write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
        recent.push(run);
    }
    let selected_recent_id = recent[6].metadata.id;
    app.recent_tasks = recent;
    // Seed unrelated background active tasks BEFORE fixing selected_task_card
    // (seed_detached_active_task updates selected_task_card as a convenience helper).
    let (bg_key1, bg_id1) = seed_detached_active_task(&mut app, &root, "bg-waiting");
    let bg_dir1 = app.active_tasks[&bg_key1].task_dir.clone().unwrap();
    let (bg_key2, bg_id2) = seed_detached_active_task(&mut app, &root, "bg-ok");
    let bg_dir2 = app.active_tasks[&bg_key2].task_dir.clone().unwrap();
    let (bg_key3, _bg_id3) = seed_detached_active_task(&mut app, &root, "bg-err");
    app.selected_task_card = Some(TaskCardSelection::Recent(selected_recent_id));
    let _ = render_to_buffer(&mut app, 60, 20);
    let scroll_before = app.dashboard_scroll;
    assert!(scroll_before > 0);

    // 1. An unrelated background active task enters WaitingForUser: must not hijack selection/scroll.
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key: bg_key1,
        result: Ok(crate::tui::TaskOutcome {
            task_id: bg_id1,
            task_dir: bg_dir1,
            status: TaskStatus::WaitingForUser,
        }),
    }));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(selected_recent_id)),
        "unrelated WaitingForUser task must not hijack selected_task_card"
    );
    let _ = render_to_buffer(&mut app, 60, 20);
    assert_eq!(
        app.dashboard_scroll, scroll_before,
        "unrelated WaitingForUser task must not jump dashboard_scroll"
    );

    // 2. An unrelated background task finishes Ok: must not hijack selection.
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key: bg_key2,
        result: Ok(crate::tui::TaskOutcome {
            task_id: bg_id2,
            task_dir: bg_dir2,
            status: TaskStatus::Completed,
        }),
    }));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(selected_recent_id)),
        "unrelated completed task must not hijack selected_task_card"
    );

    // 3. An unrelated background task finishes Err: must not hijack selection.
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key: bg_key3,
        result: Err("boom".to_owned()),
    }));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(selected_recent_id)),
        "unrelated failed task must not hijack selected_task_card"
    );
    let _ = render_to_buffer(&mut app, 60, 20);
    assert_eq!(
        app.dashboard_scroll, scroll_before,
        "unrelated finished tasks must not jump dashboard_scroll"
    );

    // 4. When the selected Active task itself finishes, remap Active -> Recent!
    let (owned_key, owned_id) = seed_detached_active_task(&mut app, &root, "owned-ok");
    let owned_dir = app.active_tasks[&owned_key].task_dir.clone().unwrap();
    app.selected_task_card = Some(TaskCardSelection::Active(owned_key));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key: owned_key,
        result: Ok(crate::tui::TaskOutcome {
            task_id: owned_id,
            task_dir: owned_dir,
            status: TaskStatus::Completed,
        }),
    }));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(owned_id)),
        "selected Active task must remap to Recent on completion"
    );
}

#[test]
fn open_core_tab_reuses_existing_core_tabs_across_split_panes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let dashboard_id = app.active_tab_id().expect("dashboard tab");
    app.open_core_tab(MainView::Settings);
    let settings_id = app.active_tab_id().expect("settings tab");
    let _ = render_to_buffer(&mut app, 140, 30);
    app.split_active_pane(PaneAxis::Horizontal);
    assert_eq!(app.pane_tree.leaf_count(), 2);
    assert_eq!(app.active_tab_id(), Some(settings_id));

    // Focusing Dashboard from Pane 2 must reuse Pane 1's Dashboard tab instead of opening a duplicate.
    let tabs_before = app.tabs.len();
    app.open_core_tab(MainView::Dashboard);
    assert_eq!(app.tabs.len(), tabs_before);
    assert_eq!(app.active_tab_id(), Some(dashboard_id));

    // Focusing Settings from Pane 1 must reuse Pane 2's Settings tab instead of opening a duplicate.
    app.open_core_tab(MainView::Settings);
    assert_eq!(app.tabs.len(), tabs_before);
    assert_eq!(app.active_tab_id(), Some(settings_id));
}
