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
