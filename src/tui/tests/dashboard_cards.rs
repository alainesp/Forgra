use super::*;

#[test]
fn dashboard_card_status_metadata_shows_aggregate_instead_of_datetime() {
    let (_temp, root) = temp_root();
    let started_at = OffsetDateTime::UNIX_EPOCH + time::Duration::days(1);
    let updated_at = started_at + time::Duration::minutes(10);
    let mut metadata = TaskMetadata::new(
        "aggregate dashboard metadata",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "render aggregate dashboard metadata".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.updated_at = updated_at;
    let mut plan = dashboard_priced_step(
        "plan",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..StepUsageMetrics::default()
        },
    );
    plan.started_at = Some(started_at + time::Duration::seconds(10));
    plan.completed_at = Some(started_at + time::Duration::seconds(30));
    let mut tests =
        dashboard_priced_step("tests", None, "gpt-5.3-codex", StepUsageMetrics::default());
    tests.started_at = Some(started_at + time::Duration::seconds(50));
    tests.completed_at = Some(started_at + time::Duration::seconds(74));
    metadata.steps = vec![plan, tests];
    let task_id = metadata.id;
    let datetime = format_time(metadata.updated_at);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut app = test_app(root);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    app.icon_mode = IconMode::Ascii;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];

    let text = render_to_text(&mut app, 140, 28);

    assert!(text.contains(&format!("{}  1m04s  ~$1.75", short_task_id(task_id))));
    assert!(!text.contains(&datetime));
    assert!(!text.contains("ctx "));
}

#[test]
fn run_confirmations_anchor_to_their_dashboard_cards() {
    let (_temp, root) = temp_root();
    let first = dashboard_recent_task(&root, "first run", TaskStatus::Completed);
    let apply = dashboard_recent_task(&root, "apply owner", TaskStatus::Completed);
    let cleanup = dashboard_recent_task(&root, "cleanup owner", TaskStatus::Failed);
    let mut app = test_app(root);
    app.recent_tasks = vec![first, apply.clone(), cleanup.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(apply.metadata.id));
    app.confirmation = Some((
        "Queue final patch application?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: apply.metadata.id,
        },
    ));

    let buffer = render_to_buffer(&mut app, 260, 28);
    let apply_card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == apply.metadata.id),
    );
    assert!(
        !buffer[(apply_card.area.x, apply_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(apply.metadata.id))
    );

    app.confirmation = Some((
        "Confirm cleanup?".to_owned(),
        ConfirmAction::CleanupSelected {
            task_id: cleanup.metadata.id,
        },
    ));
    let buffer = render_to_buffer(&mut app, 260, 28);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(cleanup.metadata.id))
    );
    let cleanup_card = main_hit(
        &app,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == cleanup.metadata.id),
    );
    assert!(
        !buffer[(cleanup_card.area.x, cleanup_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );

    let (task_key, _) = seed_active_task_tab(&mut app, "abort owner");
    app.confirmation = Some((
        "Abort this active task?".to_owned(),
        ConfirmAction::AbortTask {
            task_key,
            suppress_step_failure_dialog_on_finish: false,
        },
    ));
    let _ = render_to_buffer(&mut app, 260, 28);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Active(task_key))
    );
}
