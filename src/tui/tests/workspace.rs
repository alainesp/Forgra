use super::*;

#[test]
fn workspace_writer_flushes_latest_layout_and_recovers_after_failure() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let invalid = root.join("invalid");
    fs::write(&invalid, "file").unwrap();
    app.writer = Some(WorkspaceWriter::start(invalid));
    app.persist_tui_state();
    assert!(app.flush_workspace_writer().is_err());
    app.writer = Some(WorkspaceWriter::start(root.clone()));
    for width in 30..55 {
        app.side_panel_width = width;
        app.persist_tui_state_if_changed();
    }
    app.flush_workspace_writer().unwrap();
    assert!(app.ui_state_warning.is_none());
    assert_eq!(load_tui_state(&root).0, capture_tui_state(&app));
}

#[test]
fn dashboard_hides_old_terminal_recent_tasks_before_card_cap() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let old = OffsetDateTime::now_utc() - time::Duration::hours(13);
    let recent = OffsetDateTime::now_utc() - time::Duration::minutes(30);
    app.recent_tasks = (0..25)
        .map(|index| {
            let mut run = dashboard_recent_task(
                &root,
                &format!("old-completed-{index}"),
                TaskStatus::Completed,
            );
            run.metadata.updated_at = old;
            run
        })
        .chain(std::iter::once({
            let mut run = dashboard_recent_task(&root, "fresh-completed", TaskStatus::Completed);
            run.metadata.updated_at = recent;
            run
        }))
        .collect();

    let text = render_to_text(&mut app, 180, 32);

    assert!(text.contains("Fresh-completed"));
    assert!(!text.contains("Old-completed"));
}

#[test]
fn dashboard_keeps_old_active_and_non_terminal_recent_tasks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let visible_statuses = [
        TaskStatus::Running,
        TaskStatus::WaitingForUser,
        TaskStatus::Blocked,
        TaskStatus::Queued,
    ];
    app.recent_tasks = visible_statuses
        .iter()
        .map(|status| {
            let mut run = dashboard_recent_task(
                &root,
                &format!("old-{}", task_status_label(*status)),
                *status,
            );
            run.metadata.updated_at = old;
            run
        })
        .collect();
    let mut active_task = dashboard_recent_task(&root, "old-active", TaskStatus::Completed);
    active_task.metadata.updated_at = old - time::Duration::hours(24);
    let active_task_id = active_task.metadata.id;
    let active_task_dir = active_task.task_dir.clone();
    app.recent_tasks.push(active_task);
    let task_key = app.allocate_task_key();
    app.active_tasks.insert(
        task_key,
        ActiveTask::queued(
            active_task_id,
            active_task_dir,
            "old-active".to_owned(),
            None,
            None,
            HarnessTerminalSize::default(),
            true,
        ),
    );

    let text = render_to_text(&mut app, 180, 36);

    assert!(text.contains("Old-running"));
    assert!(text.contains("Old-waiting-for-user"));
    assert!(text.contains("Old-blocked"));
    assert!(text.contains("Old-queued"));
    assert!(!text.contains("Old-completed"));
    assert!(text.contains("Old-active"));
}

#[test]
fn archived_chat_favorite_returns_to_favorite_and_unstar_restores_archive() {
    let (_temp, root) = temp_root();
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let mut record = persist_chat_record(
        &root,
        InteractiveHarness::OpenCode,
        "archived chat star",
        InteractiveSessionStatus::Completed,
    );
    record.updated_at = old;
    record.completed_at = Some(old);
    save_interactive_session(&root, &record).unwrap();
    let session_id = record.id;
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.dashboard_max_age_hours = 1;
    app.dashboard_max_age_hours_config = Some(1);
    app.open_core_tab(MainView::ArchivedTasks);

    let buffer = render_to_buffer(&mut app, 130, 28);
    let card = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Session(id))
                if *id == session_id
        )
    });
    let favorite =
        dashboard_session_favorite_hit(&app, TaskDetailHitScope::ArchivedTasks, session_id, false);
    assert_eq!(favorite.area.y, card.area.y.saturating_add(1));
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "f");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        favorite.area.x,
        favorite.area.y,
    ));

    let stored: InteractiveSessionRecord =
        read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
    assert!(stored.favorite);
    assert_eq!(stored.updated_at, old);
    assert!(app.archived_task_cards().is_empty());
    assert_eq!(app.archived_task_card, None);

    app.open_core_tab(MainView::Dashboard);
    let buffer = render_to_buffer(&mut app, 130, 28);
    assert!(text_position(&buffer, "Favorite").is_some());
    let favorite =
        dashboard_session_favorite_hit(&app, TaskDetailHitScope::Dashboard, session_id, true);
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "*");
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Session(session_id))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );

    let stored: InteractiveSessionRecord =
        read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
    assert!(!stored.favorite);
    assert_eq!(stored.updated_at, old);
    assert!(
        app.dashboard_cards()
            .iter()
            .all(|card| card.selection != TaskCardSelection::Session(session_id))
    );
    assert!(
        app.archived_task_cards()
            .iter()
            .any(|card| card.selection == TaskCardSelection::Session(session_id))
    );
    app.open_core_tab(MainView::ArchivedTasks);
    let buffer = render_to_buffer(&mut app, 130, 28);
    let text = buffer_to_text(&buffer);
    assert!(
        text_position(&buffer, "Archived chat star").is_some(),
        "{text}"
    );
    let favorite =
        dashboard_session_favorite_hit(&app, TaskDetailHitScope::ArchivedTasks, session_id, false);
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "f");
}

#[test]
fn dashboard_visible_recent_waiting_dialog_hides_only_owner_resume_action() {
    for (presentation, label) in [
        (UserQuestionPresentation::Question, "question"),
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "checkpoint",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "plan",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "review",
        ),
        (
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            "failure",
        ),
        (
            UserQuestionPresentation::GitConflictResolution {
                step: "git".to_owned(),
            },
            "conflict",
        ),
    ] {
        let (_temp, root) = temp_root();
        let owner = waiting_question_task_with_id(
            &root,
            None,
            label,
            "approval",
            "Visible waiting dialog?",
            presentation,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
        );
        let owner_id = owner.metadata.id;
        let other = waiting_question_task_with_id(
            &root,
            None,
            "other",
            "ask",
            "Other waiting dialog?",
            UserQuestionPresentation::Question,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let other_id = other.metadata.id;
        let mut app = test_app(root);
        app.recent_tasks = vec![owner, other];
        app.selected_task_card = Some(TaskCardSelection::Recent(owner_id));

        render_to_text(&mut app, 140, 34);

        assert_eq!(
            app.visible_dashboard_user_question_dialog_owner(),
            Some(TaskCardSelection::Recent(owner_id)),
            "{label}"
        );
        assert!(
            !dashboard_action_hit_exists(
                &app,
                TaskCardSelection::Recent(owner_id),
                DashboardCardAction::Resume
            ),
            "{label}"
        );
        assert!(
            dashboard_action_hit_exists(
                &app,
                TaskCardSelection::Recent(other_id),
                DashboardCardAction::Resume
            ),
            "{label}"
        );
        assert!(
            dashboard_action_hit_exists(
                &app,
                TaskCardSelection::Recent(owner_id),
                DashboardCardAction::Cleanup
            ),
            "{label}"
        );
    }
}

#[test]
fn recent_waiting_run_without_active_activity_hides_idle() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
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
fn selected_waiting_run_dialog_is_prioritized_for_recent_and_active_cards() {
    let (_temp, root) = temp_root();
    let older = waiting_question_task_with_id(
        &root,
        None,
        "older",
        "ask",
        "Older waiting question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let selected_recent = waiting_question_task_with_id(
        &root,
        None,
        "selected",
        "ask",
        "Selected recent question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
    );
    let selected_active = waiting_question_task_with_id(
        &root,
        None,
        "active",
        "ask",
        "Selected active question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(3),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![
        older.clone(),
        selected_recent.clone(),
        selected_active.clone(),
    ];

    app.selected_task_card = Some(TaskCardSelection::Recent(selected_recent.metadata.id));
    let dialog = app
        .pending_user_question_dialog()
        .expect("selected recent dialog");
    assert_eq!(dialog.task_id, selected_recent.metadata.id);
    assert_eq!(dialog.question, "Selected recent question?");

    let (task_key, _) = seed_active_task_tab(&mut app, "active");
    app.active_tasks.get_mut(&task_key).unwrap().task_id = Some(selected_active.metadata.id);
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    let dialog = app
        .pending_user_question_dialog()
        .expect("selected active dialog");
    assert_eq!(dialog.task_id, selected_active.metadata.id);
    assert_eq!(dialog.question, "Selected active question?");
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
fn dashboard_enter_opens_latest_execution_transcript_for_recent_task() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    write_test_latest_execution_transcript(&store, "dashboard execution transcript");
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
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
    assert!(text.contains("dashboard execution transcript"));
    assert!(!text.contains("Artifact / patch"));
    assert!(!text.contains("Metadata"));
}

#[test]
fn dashboard_l_shortcut_does_not_open_label_editor_for_recent_task() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    write_test_latest_execution_transcript(&store, "saved dashboard transcript\n");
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

#[tokio::test]
async fn folder_worker_coalesces_requests_and_keeps_the_workspace_on_failure() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    let task_id = run.metadata.id;
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab = app.active_pane_tab_id().unwrap();
    render_to_text(&mut app, 130, 18);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.open_task_artifacts_folder(tab);
        app.open_task_artifacts_folder(tab);
        assert!(app.folder_launch_pending);
        render_to_text(&mut app, 130, 18);
    }
    // Repainting may also request artifact previews on the runtime channel.
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let TuiMessage::FolderOpened(result) = rx.recv().await.unwrap() {
                break result;
            }
        }
    })
    .await
    .unwrap();
    result.unwrap();
    app.handle_tui_message(TuiMessage::FolderOpened(Ok(())));
    assert!(!app.folder_launch_pending);
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
    app.handle_tui_message(TuiMessage::FolderOpened(Err("permission denied".into())));
    assert_eq!(app.error_message.as_deref(), Some("permission denied"));
    assert_eq!(app.active_pane_tab_id(), Some(tab));
    assert_eq!(app.base_dir, root);
}

#[test]
fn user_question_escape_dismissal_restores_composer_focus_with_draft() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "question");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "resume this draft");

    render_to_text(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_rx.is_empty());
    assert!(app.pending_user_question_dialog().is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "resume this draft", stale_caret);
}

#[test]
fn confirmation_cancel_buttons_restore_composer_focus_with_draft() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);

    app.confirmation = Some((
        "Keyboard cancel?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "keyboard draft");
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "keyboard draft", stale_caret);

    app.confirmation = Some((
        "Mouse cancel?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "mouse draft");
    render_to_text(&mut app, 100, 24);
    let cancel = confirmation_button_hit(&app, ConfirmationButton::Cancel);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            cancel.area.x,
            cancel.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "mouse draft", stale_caret);
}

#[test]
fn completion_result_close_click_restores_composer_focus_with_draft() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_id, _) = write_completed_ask_task(&root, "ask", "Close result", "# Answer");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(task_id);
    app.reveal_pending_modal_dialogs();
    let stale_caret = seed_modal_dismissal_composer_draft(&mut app, "close result draft");

    render_to_text(&mut app, 100, 24);
    let close = completion_result_button_hit(&app, CompletionResultDialogButton::Close);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            close.area.x,
            close.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_completion_result_dialog().is_none());
    assert_composer_focus_restored_after_modal_dismissal(&app, "close result draft", stale_caret);
}

#[test]
fn live_user_question_arrows_leave_details_and_restore_number_shortcuts() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Pick one.",
        ["First", "Second", "None of the above"]
            .map(|label| UserQuestionOption {
                label: label.to_owned(),
                description: String::new(),
                recommended: false,
            })
            .to_vec(),
    );
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };

    press(&mut app, KeyCode::Char('3'));
    press(&mut app, KeyCode::Char('1'));
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Down);
    let state = app.user_question_state.as_ref().unwrap();
    assert!(!state.editing_notes);
    assert_eq!(state.selected_option, 2);
    assert!(answer_rx.try_recv().is_err());

    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('2'));
    let state = app.user_question_state.as_ref().unwrap();
    assert_eq!(state.notes.text, "21");
    assert_eq!(state.notes.cursor, 1);
    press(&mut app, KeyCode::Up);
    let state = app.user_question_state.as_ref().unwrap();
    assert!(!state.editing_notes);
    assert_eq!(state.selected_option, 1);
    assert!(answer_rx.try_recv().is_err());

    press(&mut app, KeyCode::Char('1'));
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "First");
    assert!(answer.answer.get("notes").is_none());
    assert_eq!(answer.notes, None);
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn footer_workspace_path_is_configurable() {
    let (_temp, root) = temp_root();
    write_tui_config(
        &root,
        r#"{"footer":{"fields":["workspace","workspace_path"]}}"#,
    );
    let mut app = test_app(root.clone());

    let text = render_to_text(&mut app, 120, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.contains(&workspace_name(&root)));
    assert!(footer.contains(root.as_str()));
}

#[test]
fn scheduler_restores_dependency_waiting_tasks() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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

    assert!(app.active_tasks.values().any(|active| {
        active.task_id == Some(waiting.metadata.id)
            && active.phase == super::super::scheduler::ActiveTaskPhase::Queued
    }));
}

#[test]
fn scheduler_restore_ignores_stopped_run_with_stale_launch_manifest() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    let mut run = queued_recent_task(&root, "stopped", OffsetDateTime::UNIX_EPOCH);
    run.metadata.status = TaskStatus::Stopped;
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    write_resume_manifest(&run);
    app.recent_tasks = vec![run.clone()];

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert!(app.active_tasks.is_empty());
    assert!(app.status_message.is_none());
}

#[test]
fn scheduler_restore_ignores_automation_run_with_launch_manifest() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    let mut run = queued_recent_task(&root, "automation", OffsetDateTime::UNIX_EPOCH);
    run.metadata.automation_source = Some(crate::artifacts::AutomationTaskSource {
        rule_id: "nightly".to_owned(),
        trigger_kind: crate::artifacts::AutomationTriggerKind::Schedule,
        fire_key: "schedule:nightly:test".to_owned(),
        fired_at: OffsetDateTime::UNIX_EPOCH,
        tracker_issue: None,
    });
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    write_resume_manifest(&run);
    app.recent_tasks = vec![run.clone()];

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert!(app.active_tasks.is_empty());
    assert!(app.status_message.is_none());
}

#[test]
fn scheduler_restore_keeps_only_automatic_audit_queue_now_tasks_detached() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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

    project_fixture_tasks(&mut app);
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
fn scheduler_restores_serial_predecessors_from_launch_manifest() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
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

    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    let active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(serial.metadata.id))
        .expect("restored serial active task");
    assert_eq!(active.serial_predecessors, [predecessor.metadata.id]);
    assert_eq!(
        active.phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
}

#[test]
fn doctor_pane_renders_recent_crash_summaries() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![CrashSummary {
            path: ".forgra/crashes/1-2.md".to_owned(),
            timestamp_utc: "1970-01-01T00:00:00Z".to_owned(),
            unix_ms: 1,
            pid: 2,
            kind: "panic".to_owned(),
            summary: "boom".to_owned(),
        }],
    });
    app.open_core_tab(MainView::Doctor);

    let text = render_to_text(&mut app, 100, 24);

    assert!(text.contains("Recent Crashes"), "{text}");
    assert!(text.contains("panic pid=2 boom"), "{text}");
    assert!(text.contains(".forgra/crashes/1-2.md"), "{text}");
}

#[test]
fn doctor_pane_renders_delete_button_per_recent_crash() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![
            CrashSummary {
                path: ".forgra/crashes/1-2.md".to_owned(),
                timestamp_utc: "1970-01-01T00:00:00Z".to_owned(),
                unix_ms: 1,
                pid: 2,
                kind: "panic".to_owned(),
                summary: "first".to_owned(),
            },
            CrashSummary {
                path: ".forgra/crashes/3-4.md".to_owned(),
                timestamp_utc: "1970-01-01T00:00:03Z".to_owned(),
                unix_ms: 3,
                pid: 4,
                kind: "tui_error".to_owned(),
                summary: "second".to_owned(),
            },
        ],
    });
    app.open_core_tab(MainView::Doctor);

    let text = render_to_text(&mut app, 100, 40);

    assert_eq!(text.matches("[ Delete ]").count(), 2, "{text}");
    let delete_indices = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DoctorCrashDelete(index) => Some(index),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(delete_indices, vec![0, 1]);
}

#[tokio::test]
async fn onboarding_failed_apply_restores_review_before_skip() {
    use crate::workflows::types::ReviewMinimum;
    for failure in ["config", "trust", "tui", "concurrent"] {
        let fail_trust = failure == "trust";
        let (_temp, root) = temp_root();
        init_git_repo(&root);
        let path = crate::harness_config::config_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if fail_trust {
            fs::write(&path, r#"{"review":{"minimum_impact":"high"}}"#).unwrap();
        }
        let mut app = TuiApp::new(root.clone()).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.handle_tui_message(TuiMessage::DoctorFinished(onboarding_harness_report(
            true, false,
        )));
        let wizard = app.onboarding.as_mut().unwrap();
        wizard.automation = OnboardingAutomationChoice::Auto;
        wizard.model_preset = crate::harness_config::ModelPreset::Cheap;
        wizard.minimum = ReviewMinimum::Low;
        wizard.test_commands = vec![passing_onboarding_test_command(&root, "save-check")];
        let target = if failure == "config" {
            path.clone()
        } else if fail_trust {
            crate::codex_trust::trust_path_for_repo(&root).unwrap()
        } else {
            tui_config_path(&root)
        };
        let config_path = path.clone();
        let fault = set_before_persist_fault_hook(move |path| {
            if path == target.as_std_path() {
                if failure == "concurrent" {
                    fs::write(&config_path, r#"{"review":{"minimum_impact":"high"}}"#)?;
                }
                anyhow::bail!("injected onboarding failure");
            }
            Ok(())
        });
        app.apply_onboarding_with_adapters(&tx, HarnessAdapterMap::new());
        receive_and_handle_onboarding_test_run_finished(&mut app, &mut rx).await;
        drop(fault);
        assert_eq!(app.onboarding.as_ref().unwrap().minimum, ReviewMinimum::Low);
        let error = app.error_message.as_deref().unwrap();
        assert!(error.contains("injected onboarding failure"), "{error}");
        if failure == "concurrent" {
            assert!(error.contains("changed during onboarding"), "{error}");
        }
        let wizard = app.onboarding.as_ref().unwrap();
        assert!(wizard.last_test_result.as_ref().unwrap().passed);
        assert_eq!(
            wizard.test_run_command_statuses,
            [OnboardingCommandStatus::Success]
        );
        assert!(!tui_config_path(&root).exists());
        assert_eq!(
            app.forgra_config.model_preset,
            crate::harness_config::ModelPreset::Balance
        );
        if failure == "config" {
            app.apply_onboarding_with_adapters(&tx, HarnessAdapterMap::new());
            if app.onboarding.is_some() {
                receive_and_handle_onboarding_test_run_finished(&mut app, &mut rx).await;
            }
            assert!(app.onboarding.is_none(), "{:?}", app.error_message);
            assert_eq!(
                app.forgra_config.model_preset,
                crate::harness_config::ModelPreset::Cheap
            );
            continue;
        }
        let expected = if fail_trust {
            "Codex trust update failed"
        } else {
            "TUI config save failed"
        };
        let buffer = render_to_buffer(&mut app, 72, 15);
        assert_eq!(
            row_containing(&buffer, expected),
            Some(onboarding_body_hit(&app).body_area.bottom())
        );
        app.skip_onboarding();
        assert!(app.onboarding.is_none());
        if fail_trust || failure == "concurrent" {
            let saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(
                saved,
                serde_json::json!({"review":{"minimum_impact":"high"}})
            );
        } else {
            assert!(!path.exists());
        }
    }
}

#[test]
fn git_diff_initial_and_restored_hunk_anchors_remap_to_wrapped_visual_position() {
    let document = synthetic_diff_document(
        &[
            "same long context that wraps wraps wraps wraps wraps wraps wraps",
            "same-1",
            "same-2",
            "old",
        ],
        &[
            "same long context that wraps wraps wraps wraps wraps wraps wraps",
            "same-1",
            "same-2",
            "new",
        ],
    );
    let mut restored = synthetic_diff_tab(document.clone());
    restore_git_diff_tab_position(&mut restored, GitDiffLayoutMode::Auto, true, None, None);

    for (label, expected_scroll, tab) in [
        ("initial", 0, synthetic_diff_tab(document)),
        ("restored", 0, restored),
    ] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.push_tab(MainTabKind::GitDiff(tab));

        assert_eq!(
            active_git_diff_scroll(&app),
            Some(expected_scroll),
            "{label}"
        );
        render_to_buffer(&mut app, 76, 18);
        let selected = active_git_diff_cursor(&app).unwrap();
        assert!(
            app.layout
                .git_diff_row_hits
                .iter()
                .any(|hit| hit.display_index == selected),
            "{label}"
        );
    }
}

#[test]
fn git_diff_restores_the_hunk_at_the_saved_cursor_and_keeps_viewport_context() {
    let document = synthetic_diff_document(
        &["old-1", "a", "b", "c", "d", "old-2"],
        &["new-1", "a", "b", "c", "d", "new-2"],
    );
    let mut saved = synthetic_diff_tab(document.clone());
    saved.layout_mode = GitDiffLayoutMode::Unified;
    navigate_git_diff_hunk(&mut saved, 1, 120);

    let mut restored = synthetic_diff_tab(document);
    restore_git_diff_tab_position(
        &mut restored,
        saved.layout_mode,
        saved.collapse_unchanged,
        saved.cursor_anchor.clone(),
        saved.viewport_anchor.clone(),
    );
    assert_eq!(restored.cursor_anchor, saved.cursor_anchor);
    assert_eq!(restored.viewport_anchor, saved.viewport_anchor);
    assert_eq!((restored.cursor, restored.scroll), (6, 3));
    assert_eq!(restored.hunk_index, Some(1));
    navigate_git_diff_hunk(&mut restored, -1, 120);
    assert_eq!((restored.cursor, restored.scroll), (0, 0));
    assert_eq!(restored.hunk_index, Some(0));
}

#[test]
fn recent_crash_warning_is_rendered_non_blocking() {
    let (_temp, root) = temp_root();
    let crashes = forgra_root(&root).join("crashes");
    fs::create_dir_all(&crashes).unwrap();
    let unix_ms = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    fs::write(
        crashes.join(format!("{unix_ms}-44.md")),
        format!(
            "# Forgra Crash Report\n\n| Field | Value |\n| --- | --- |\n| Kind | panic |\n| Timestamp UTC | now |\n| Unix Millis | {unix_ms} |\n| PID | 44 |\n| Summary | startup boom |\n"
        ),
    )
    .unwrap();

    let mut app = test_app(root);
    let text = render_to_text(&mut app, 150, 20);

    assert!(text.contains("Recent Forgra crash reports"), "{text}");
    assert!(text.contains("last 7 days"), "{text}");
    assert!(!text.contains("Open Doctor for details."), "{text}");
    assert!(text.contains("[ Open Doctor ]"), "{text}");
    app.open_core_tab(MainView::Settings);
    let text = render_to_text(&mut app, 150, 20);
    assert!(text.contains("Settings"), "{text}");
    assert!(text.contains("Recent Forgra crash reports"), "{text}");
    assert!(text.contains("[ Open Doctor ]"), "{text}");
    main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenDoctor)
    });
}

#[test]
fn recent_crash_warning_hides_open_doctor_button_inside_doctor() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.crash_warning =
        Some("Recent Forgra crash reports: 1 in the last 7 days; newest now.".to_owned());
    app.open_core_tab(MainView::Doctor);

    let text = render_to_text(&mut app, 110, 20);

    assert!(text.contains("Recent Forgra crash reports"), "{text}");
    assert!(!text.contains("[ Open Doctor ]"), "{text}");
    assert!(
        !app.layout
            .main_content_hits
            .iter()
            .any(|hit| matches!(hit.kind, MainContentHitKind::WarningOpenDoctor))
    );
}

#[test]
fn recent_crash_warning_open_doctor_button_uses_current_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.crash_warning =
        Some("Recent Forgra crash reports: 1 in the last 7 days; newest now.".to_owned());
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 130, 24);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenDoctor)
    });
    let pane_count = app.pane_tree.leaf_count();

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert_eq!(app.pane_tree.leaf_count(), pane_count);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
}

#[test]
fn restored_audit_codebase_extractor_preserves_request_and_stays_quiet() {
    let (_temp, root) = temp_git_root();
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "queue apply",
        json!({ "modules": [audit_module_json("Queue", ["src/queue.rs"])] }),
    );
    let mut metadata: TaskMetadata = read_json(task_metadata_path(&task_dir)).unwrap();
    metadata.status = TaskStatus::Queued;
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
    let request = AuditCodebaseExtractorRequest {
        target: root.clone(),
        options: TaskOptions::with_step_harness_overrides([(
            "ask".to_owned(),
            StepHarnessOverride {
                model: Some("gpt-restored-audit".to_owned()),
                ..StepHarnessOverride::default()
            },
        )]),
        focus: "queue apply".to_owned(),
        deep: true,
        max_modules: 4,
        yes: false,
        findings_action: AuditFindingsAction::Dialog,
        min_severity: Some(AuditSeverity::Medium),
        selected_workflow_id: "plan_implement_review".to_owned(),
        selected_workflow_options: TaskOptions::default(),
    };
    let input = WorkflowInput {
        user_prompt: "queue apply".to_owned(),
        target: root.clone(),
        input: Some(json!({
            "audit_codebase": {
                "focus": "queue apply",
                "deep": true,
                "max_modules": 4,
                "selected_workflow_id": "plan_implement_review",
            }
        })),
        image_attachments: Vec::new(),
    };
    let manifest = super::super::scheduler::TuiLaunchManifest::start_workflow(
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID.to_owned(),
        input,
        1,
        TaskOptions::default(),
    )
    .with_audit_codebase_request(request);
    super::super::scheduler::write_tui_launch_manifest(&task_dir, &manifest).unwrap();

    let (mut app, app_tx, _) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    project_fixture_tasks(&mut app);
    app.restore_queued_tasks(&app_tx);

    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.pending_audit_codebase_extractors.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert!(active.tab_id.is_none());
    assert_eq!(
        app.pending_audit_codebase_extractors
            .get(&task_id)
            .and_then(|request| request
                .options
                .harness_override_for_step("ask")
                .and_then(|override_config| override_config.model.as_deref())),
        Some("gpt-restored-audit")
    );
    assert_eq!(
        app.pending_audit_codebase_extractors
            .get(&task_id)
            .and_then(|request| request.min_severity),
        Some(AuditSeverity::Medium)
    );
}

#[test]
fn chat_draft_async_start_failure_restores_inactive_draft() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(Vec::new());
        let dashboard = app.active_pane_tab_id().unwrap();
        app.open_chat_draft(harness, InteractivePreset::Review, 0);
        let id = app.active_pane_tab_id().unwrap();
        app.handle_composer_paste_text("/plan try again\nsecond\nthird");
        assert!(!app.composer.collapsed_pastes.is_empty());
        app.add_composer_png_attachment(composer_png_attachment("sample.png", 2, 1, 8))
            .unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
        if harness == InteractiveHarness::Antigravity {
            app.close_active_tab();
            assert!(app.pane_tree.pane_for_tab(id).is_none());
        }
        app.activate_tab_by_id(dashboard);
        app.handle_codex_session_event(
            id,
            CodexSessionEvent::Failed {
                error: "initialization failed".into(),
            },
        );
        assert!(app.composer.prompt_history.is_empty());
        assert!(app.interactive_sessions[0].live_tab_id.is_none());
        assert_eq!(app.active_pane_tab_id(), Some(dashboard));
        assert!(app.pane_tree.pane_for_tab(id).is_some());
        app.activate_tab_by_id(id);
        assert!(app.focused_chat().unwrap().is_draft);
        assert_eq!(app.composer.prompt, "/plan try again\nsecond\nthird");
        assert!(!app.composer.collapsed_pastes.is_empty());
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert!(app.composer.prompt_history.is_empty());
        app.focus_pane = FocusPane::Composer;
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 2);
        app.activate_tab_by_id(dashboard);
        app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
        assert_eq!(
            app.composer.prompt_history,
            ["/plan try again\nsecond\nthird"]
        );
        app.activate_tab_by_id(id);
        assert!(!app.composer.has_chat_input());
    }
}

#[test]
fn composer_keyboard_vertical_selection_wraps_wide_characters_and_restores_column() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let send = |app: &mut TuiApp, key: KeyEvent| {
        app.handle_key(key, &app_tx, &log_tx).unwrap();
    };
    let area = Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 5, 3);
    app.layout.composer_prompt = Some(area);
    let prompt = "abcdefgh\nx\nabcdefgh";
    app.composer.set_prompt(prompt.to_owned());
    app.composer.cursor = 4;
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((4, 8)));
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((4, 10)));
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((4, 15)));
    assert_eq!(app.composer.cursor, 15);
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((4, 10)));
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), Some((4, 8)));
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), None);

    let prompt = "abcdefgh";
    app.composer.set_prompt(prompt.to_owned());
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((0, 5)));
    assert_eq!(&app.composer.prompt[0..5], "abcde");
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((0, 8)));
    let _ = take_test_clipboard_text();
    send(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().as_deref(), Some(prompt));

    app.layout.composer_prompt = Some(Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 3, 3));
    app.composer.set_prompt("a界b".to_owned());
    app.composer.cursor = 0;
    send(&mut app, shift_key(KeyCode::Down));
    assert_eq!(composer_selection_bounds(&app), Some((0, 4)));
    assert_eq!(&app.composer.prompt[0..4], "a界");
    send(&mut app, shift_key(KeyCode::Up));
    assert_eq!(composer_selection_bounds(&app), None);

    let _ = take_test_clipboard_text();
    let pasted = "one\ntwo\nthree";
    app.composer.set_prompt("top\n".to_owned());
    app.composer.cursor = 4;
    app.handle_paste(pasted).unwrap();
    app.handle_paste("bottom").unwrap();
    let prompt = app.composer.prompt.clone();
    assert_eq!(prompt, format!("top\n{pasted}bottom"));
    app.composer.clear_selection();
    app.composer.cursor = prompt.len();
    let mut previous = prompt.len();
    for _ in 0..32 {
        send(&mut app, shift_key(KeyCode::Up));
        let focus = app.composer.cursor;
        if previous == 0 {
            break;
        }
        assert!(focus < previous, "{previous} -> {focus}");
        previous = focus;
        if focus == 0 {
            break;
        }
    }
    assert_eq!(previous, 0);
    assert_eq!(composer_selection_bounds(&app), Some((0, prompt.len())));
    send(&mut app, ctrl_key('c'));
    assert_eq!(take_test_clipboard_text().as_deref(), Some(prompt.as_str()));
    assert_eq!(app.composer.prompt, prompt);
}

#[test]
fn composer_history_up_down_restores_draft_and_detaches_on_edit() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.prompt_history = vec!["old".to_owned(), "new".to_owned()];
    app.composer.set_prompt("draft".to_owned());

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "new");
    assert_eq!(app.composer.cursor, "new".len());

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "old");

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "new");

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.composer.prompt, "draft");

    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "new!");
    assert!(app.composer.history_index.is_none());
}

#[test]
fn difficulty_composer_modes_restore_selections_and_render_without_io() {
    use crate::task_options::RoleSelection;
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.forgra_config.replan.minimum_difficulty = crate::harness_config::RefactorMinimum::High;
    expand_workflow_collapsible_steps(&mut app);
    let workflow = app.composer.workflow_id.clone();
    let graph = app.workflow_graph_for_id(&workflow).unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            app.handle_key(
                KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            render_to_text(&mut app, 240, 30);
            composer_workflow_field_hit(&app, "replan", ComposerWorkflowField::Effort);
            let hit = composer_workflow_field_hit(&app, "implement", ComposerWorkflowField::Effort);
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ));
            app.handle_composer_popover_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            assert!(app.workflow_node_override(&workflow, "implement").is_none());
        }
    }
    let toggle = |app: &mut TuiApp| {
        let entries = app.composer_workflow_title_menu_entries_for_step_id("implement");
        let selected = entries
            .iter()
            .position(|entry| {
                let entry = format!("{entry:?}");
                entry.contains("Use manual settings") || entry.contains("Use profiles")
            })
            .expect("profile selection action");
        app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
            step_id: "implement".into(),
            selected,
        });
        app.handle_composer_popover_key(enter);
    };
    render_to_text(&mut app, 240, 30);
    let hit = composer_workflow_field_hit(&app, "review", ComposerWorkflowField::Model);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    app.handle_composer_popover_key(enter);
    assert_eq!(
        app.workflow_node_override(&workflow, "review")
            .unwrap()
            .role_selection,
        Some(RoleSelection::Manual)
    );
    assert!(app.workflow_node_override(&workflow, "implement").is_none());
    app.update_workflow_node_override(&workflow, "review", |node| {
        node.approval_policy = Some(ApprovalPolicy::FullAccess);
        node.codex_service_tier = Some(CodexServiceTierOverride::Fast);
    });
    let options = app.workflow_options(&workflow);
    let review = options.harness_override_for_step("review").unwrap();
    assert_eq!(review.approval_policy, Some(ApprovalPolicy::FullAccess));
    assert_eq!(
        review.codex_service_tier,
        Some(CodexServiceTierOverride::Fast)
    );
    assert!(
        options
            .without_composer_role_selections(&workflow)
            .harness_override_for_step("review")
            .is_none()
    );
    toggle(&mut app);
    let local = app.workflow_node_override(&workflow, "implement").unwrap();
    assert_eq!(local.role_selection, Some(RoleSelection::Manual));
    assert_eq!(local.effort, None);
    assert_eq!(
        app.effective_workflow_step_profile(&workflow, graph.step("implement").unwrap())
            .effort
            .as_deref(),
        Some("low")
    );
    app.update_workflow_node_override(&workflow, "implement", |o| o.effort = Some("low".into()));
    toggle(&mut app);
    drop(app);
    let mut app = test_app(root);
    let opts = app.workflow_options(&workflow);
    assert_eq!(
        opts.harness_override_for_step("implement")
            .unwrap()
            .role_selection,
        Some(RoleSelection::ByDifficulty)
    );
    assert!(opts.harness_override_for_step("review").unwrap().manual());
    let layout = app.composer_workflow_graph_layout(&workflow, &graph);
    assert_eq!(layout.nodes[2].detail, "Codex / Astra 6.3 / Multiple");
    toggle(&mut app);
    assert_eq!(
        app.composer_workflow_graph_layout(&workflow, &graph).nodes[2].detail,
        "Codex / Astra 6.3 / low"
    );
    assert_eq!(
        interactive_preset_role(InteractivePreset::Default),
        HarnessRole::ImplementMedium
    );
    assert_eq!(
        interactive_preset_role(InteractivePreset::Review),
        HarnessRole::ReviewHigh
    );
}

#[test]
fn difficulty_settings_wide_restores_labels_ranges_and_expands_models() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "implement_high": {
                    "harness": "codex",
                    "model": "implement-test-model",
                    "effort": "high"
                },
                "review_high": {
                    "harness": "codex",
                    "model": "review-test-model",
                    "effort": "high"
                }
            },
            "roles": {
                "implement_high": "implement_high",
                "review_high": "review_high"
            }
        }"#,
    );
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    let implement_high = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::ImplementHigh)
        .unwrap();
    let review_high = settings_roles()
        .iter()
        .position(|info| info.role == HarnessRole::ReviewHigh)
        .unwrap();
    let measured_model_width = UnicodeWidthStr::width("implement-test-model") as u16;
    render_to_buffer(&mut app, 120, 50);
    let compact_model_width = settings_cell_hit(&app, implement_high, SettingsColumn::Model)
        .area
        .width;
    assert_eq!(compact_model_width, 8);
    assert!(compact_model_width < measured_model_width);

    let group_layout = |app: &TuiApp, role_index| {
        let cells = super::settings::settings_role_cell_areas(app, role_index);
        let group_x = cells[0].x;
        cells.map(|area| (area.x - group_x, area.width))
    };
    let mut previous = compact_model_width;
    let mut saw_intermediate = false;
    let mut saw_full_model = false;
    let mut previous_implement_gaps = [1, 1, 1, 1];
    let mut previous_review_gaps = [1, 1, 1, 1];
    for terminal_width in (122..=240).step_by(2) {
        render_to_buffer(&mut app, terminal_width, 50);
        let implement = group_layout(&app, implement_high);
        let model_width = implement[1].1;
        assert!(
            (previous..=measured_model_width).contains(&model_width),
            "model width changed from {previous} to {model_width} at {terminal_width}"
        );
        previous = model_width;
        let gaps_of = |layout: [(u16, u16); 5]| {
            [
                layout[1].0 - (layout[0].0 + layout[0].1),
                layout[2].0 - (layout[1].0 + layout[1].1),
                layout[3].0 - (layout[2].0 + layout[2].1),
                layout[4].0 - (layout[3].0 + layout[3].1),
            ]
        };
        let implement_gaps = gaps_of(implement);
        let review_gaps = gaps_of(group_layout(&app, review_high));
        for (gap, previous_gap) in implement_gaps.iter().zip(previous_implement_gaps) {
            assert!(
                matches!(gap, 1 | 2) && *gap >= previous_gap,
                "implement gap changed from {previous_gap} to {gap} at {terminal_width}"
            );
        }
        for (gap, previous_gap) in review_gaps.iter().zip(previous_review_gaps) {
            assert!(
                matches!(gap, 1 | 2) && *gap >= previous_gap,
                "review gap changed from {previous_gap} to {gap} at {terminal_width}"
            );
        }
        previous_implement_gaps = implement_gaps;
        previous_review_gaps = review_gaps;
        if model_width < measured_model_width {
            saw_intermediate |= model_width > compact_model_width;
            continue;
        }
        if !saw_full_model {
            assert!(terminal_width < 240, "must exercise further widening");
        }
        saw_full_model = true;
    }
    assert!(
        saw_full_model,
        "model should eventually reach its measured width"
    );
    assert_eq!(
        previous_implement_gaps,
        [2, 2, 2, 2],
        "implement gaps should all widen at the widest terminal"
    );
    assert_eq!(
        previous_review_gaps,
        [2, 2, 2, 2],
        "review gaps should all widen at the widest terminal"
    );
    assert!(
        saw_intermediate,
        "model should grow through intermediate widths"
    );
    let buffer = render_to_buffer(&mut app, 240, 50);
    let panel = app.layout.role_panels[1];
    assert_eq!(app.settings.layout_mode, SettingsLayoutMode::Paired);
    assert_eq!(panel.height, 8);
    let inner_y = panel.y + 1;
    let row = |offset: usize| {
        buffer_row_text(
            &buffer,
            inner_y + offset as u16,
            panel.x + 1,
            panel.width - 2,
        )
    };
    let header_fields = row(1);
    for label in ["Harness", "Model", "Effort", "Speed", "Approval"] {
        assert_eq!(
            header_fields.matches(label).count(),
            2,
            "{label}: {header_fields}"
        );
    }
    assert_eq!(header_fields.matches("Tier").count(), 0, "{header_fields}");
    assert_eq!(header_fields.matches("Score").count(), 1, "{header_fields}");
    let score_x = header_fields.find("Score").unwrap();
    for (offset, range) in [(2, "9–10"), (3, "7–8"), (4, "4–6"), (5, "1–3")] {
        let line = row(offset);
        assert!(line.starts_with(range), "{line}");
        assert_eq!(
            line.get(score_x..score_x + range.len()),
            Some(range),
            "{line}"
        );
    }
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Ask the User"), "{text}");
    assert!(text.contains("Standard"), "{text}");
    assert_eq!(
        settings_cell_hit(&app, implement_high, SettingsColumn::Model)
            .area
            .width,
        measured_model_width
    );
}

#[test]
fn auto_pane_creation_hides_and_restores_side_panel_by_threshold() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    while app.pane_tree.leaf_count() < 5 {
        render_to_text(&mut app, 220, 60);
        app.push_tab_auto_panel(MainTabKind::Core(MainView::Doctor));
    }

    assert_eq!(app.pane_tree.leaf_count(), 5);
    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden());

    app.force_close_pane(app.active_pane_id);

    assert_eq!(app.pane_tree.leaf_count(), 4);
    assert!(app.side_panel_visible);
    assert!(!app.side_panel_auto_hidden());
}

#[tokio::test(flavor = "current_thread")]
async fn review_denies_workspace_approval() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    options.preset = InteractivePreset::Review;
    for (method, params, expected) in [
        ("item/fileChange/requestApproval", json!({}), false),
        (
            "item/commandExecution/requestApproval",
            json!({"command":"git diff --check"}),
            true,
        ),
        (
            "item/commandExecution/requestApproval",
            json!({"command":"git remote -v"}),
            false,
        ),
        (
            "item/commandExecution/requestApproval",
            json!({"command":"git ls-files", "cmd":"git add ."}),
            false,
        ),
    ] {
        let approved = resolve_codex_session_approval(CodexSessionApprovalRequest {
            context: CodexSessionApprovalContext {
                identity: CodexSessionTurnIdentity {
                    tab_id: 7,
                    session_id: uuid::Uuid::new_v4(),
                    turn_index: 1,
                    turn_generation: 3,
                },
                base_dir: &root,
                options: &options,
                cancellation_token: CancellationToken::new(),
                output_buffer: None,
                app_tx: app_tx.clone(),
            },
            method,
            params: &params,
        })
        .await
        .unwrap();

        assert_eq!(approved, expected);
    }
    assert!(app_rx.try_recv().is_err());
}

#[test]
fn codex_session_question_dialog_hides_and_restores_from_session_focus() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);
    assert!(app.pending_user_question_dialog().is_some());
    assert_eq!(app.layout.user_question_option_hits.len(), 1);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_receiver.try_recv().is_err());
    assert!(app.pending_user_question_dialog().is_none());
    assert!(app.dismissed_user_questions.contains(&key));
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::CodexSession(tab)) if tab.pending_question.is_some())
    );

    app.activate_tab_by_id(tab_id);

    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn hidden_codex_session_question_restores_when_switching_active_pane_tab() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let dashboard_id = app.active_pane_tab_id().expect("dashboard tab");
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.dismissed_user_questions.contains(&key));
    app.switch_active_pane_tab(-1);
    assert_eq!(app.active_pane_tab_id(), Some(dashboard_id));
    assert!(app.dismissed_user_questions.contains(&key));

    app.switch_active_pane_tab(1);

    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn hidden_codex_session_question_restores_when_focusing_session_pane() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let dashboard_pane = app.active_pane_id;
    render_to_text(&mut app, 120, 30);
    app.split_active_pane_right();
    let codex_pane = app.active_pane_id;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    let buffer = render_to_buffer(&mut app, 320, 30);
    let pane = app
        .layout
        .pane_hits
        .iter()
        .find(|hit| hit.tab_id == Some(tab_id))
        .expect("chat pane")
        .content;
    let y = pane.y + pane.height / 2;
    assert_eq!(buffer_row_text(&buffer, y, pane.x - 2, 2), "──");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.dismissed_user_questions.contains(&key));
    app.focus_pane(dashboard_pane);
    assert_eq!(app.active_pane_id, dashboard_pane);
    assert!(app.dismissed_user_questions.contains(&key));

    app.focus_pane(codex_pane);

    assert_eq!(app.active_pane_id, codex_pane);
    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn codex_session_hidden_question_restores_from_command_palette() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let key = UserQuestionKey::codex_session(tab_id, 1);

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Choose a path.".to_owned(),
            options: vec![UserQuestionOption {
                label: "Continue".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender: mpsc::unbounded_channel().0,
        },
    );
    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dismissed_user_questions.contains(&key));

    let entry = app
        .palette_entries("choose a path")
        .into_iter()
        .find(|entry| {
            matches!(
                &entry.kind,
                PaletteEntryKind::CodexQuestion {
                    key: entry_key,
                    tab_id: entry_tab_id,
                } if entry_key == &key && *entry_tab_id == tab_id
            )
        })
        .expect("codex question palette entry");

    app.execute_palette_entry(entry, &app_tx);
    let text = render_to_text(&mut app, 100, 24);

    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(!app.dismissed_user_questions.contains(&key));
    assert!(text.contains("Choose a path."), "{text}");
    assert_eq!(app.layout.user_question_option_hits.len(), 1);
}

#[test]
fn old_tui_state_files_default_workspace_restore_fields() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(forgra_root(&root)).unwrap();
    fs::write(
        tui_state_path(&root),
        serde_json::to_string_pretty(&json!({
            "side_panel_width": 44,
            "prompt_history": ["old"]
        }))
        .unwrap(),
    )
    .unwrap();

    let (state, warning) = load_tui_state(&root);
    let app = test_app(root);

    assert!(warning.is_none());
    assert_eq!(state.side_panel_width, Some(44));
    assert!(state.tabs.is_empty());
    assert!(state.pane_tree.is_none());
    assert_eq!(state.prompt_history, vec!["old"]);
    assert_eq!(state.charts, ChartsFilterState::default());
    assert_eq!(app.side_panel_width, 44);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn new_tui_workspace_state_round_trips() {
    let (_temp, root) = temp_root();
    let state = TuiState {
        side_panel_visible: Some(true),
        active_side_panel: Some("explorer".to_owned()),
        focus_pane: Some("main".to_owned()),
        active_pane_id: Some(7),
        active_tab_id: Some(42),
        next_tab_id: Some(43),
        next_pane_id: Some(8),
        explorer_expanded_paths: vec![".".to_owned(), "src".to_owned()],
        explorer_selected_path: Some("src/lib.rs".to_owned()),
        git_panel_focus: Some("status".to_owned()),
        tabs: vec![WorkspaceTabState {
            id: 42,
            kind: WorkspaceTabKindState::Core {
                view: "dashboard".to_owned(),
            },
        }],
        pane_tree: Some(WorkspacePaneNode::Leaf {
            id: 7,
            tab_ids: vec![42],
            active: 0,
            tab_scroll: 0,
        }),
        ..TuiState::default()
    };

    save_tui_state(&root, state.clone()).unwrap();
    let (loaded, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(loaded, state);
}

#[test]
fn git_diff_workspace_state_round_trips_current_fields_and_rejects_legacy_fields() {
    let (_temp, root) = temp_root();
    let tab = WorkspaceTabState {
        id: 9,
        kind: WorkspaceTabKindState::GitDiff {
            target: WorkspaceGitDiffTargetState::Worktree {
                path: "src/lib.rs".to_owned(),
                old_path: None,
                status: "unstaged".to_owned(),
            },
            layout_mode: "unified".to_owned(),
            collapse_unchanged: false,
            cursor_anchor: Some(GitDiffAnchor {
                old_line: Some(12),
                new_line: Some(13),
                side: GitDiffAnchorSide::New,
            }),
            viewport_anchor: Some(GitDiffAnchor {
                old_line: Some(8),
                new_line: Some(8),
                side: GitDiffAnchorSide::Both,
            }),
        },
    };
    let state = TuiState {
        tabs: vec![tab.clone()],
        ..TuiState::default()
    };
    save_tui_state(&root, state).unwrap();
    let (loaded, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(loaded.tabs, vec![tab]);

    assert!(
        serde_json::from_value::<WorkspaceTabState>(serde_json::json!({
            "id": 10,
            "kind": "git_diff",
            "target": { "target": "worktree", "path": "src/lib.rs", "status": "unstaged" },
            "scroll": 3,
            "hunk_index": 1
        }))
        .is_err()
    );
}

#[test]
fn workspace_restore_applies_side_explorer_git_and_focus_state() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src").join("lib.rs"), "pub fn lib() {}\n").unwrap();
    save_tui_state(
        &root,
        TuiState {
            side_panel_visible: Some(false),
            side_panel_auto_hidden: Some(true),
            active_side_panel: Some("git".to_owned()),
            side_panel_width: Some(37),
            focus_pane: Some("side".to_owned()),
            explorer_expanded_paths: vec!["src".to_owned(), "..".to_owned()],
            explorer_selected_path: Some("src/lib.rs".to_owned()),
            git_panel_focus: Some("history".to_owned()),
            git_selected_line: Some(7),
            git_history_selected_line: Some(3),
            git_history_scroll: Some(2),
            git_history_expanded_commit: Some("abc123".to_owned()),
            git_history_height_percent: Some(66),
            ..TuiState::default()
        },
    )
    .unwrap();

    let mut app = test_app(root.clone());
    app.reconcile_side_panel(90);

    assert!(!app.side_panel_visible);
    assert!(app.side_panel_auto_hidden());
    assert_eq!(app.active_side_panel, SidePanel::Git);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.side_panel_width, 37);
    assert!(app.explorer.expanded.contains(&root.join("src")));
    assert!(!app.explorer.expanded.contains(&root.join("..")));
    assert_eq!(
        app.explorer.selected_row().map(|row| row.path.clone()),
        Some(root.join("src").join("lib.rs"))
    );
    assert_eq!(app.git_panel_focus, GitPanelFocus::History);
    assert_eq!(app.git_selected_line, 7);
    assert_eq!(app.git_history_selected_line, 3);
    assert_eq!(app.git_history_scroll, 2);
    assert_eq!(app.git_history_height_percent, 66);
}

#[test]
fn workspace_restore_accepts_backlog_side_panel() {
    let (_temp, root) = temp_root();
    save_tui_state(
        &root,
        TuiState {
            side_panel_visible: Some(true),
            active_side_panel: Some("backlog".to_owned()),
            focus_pane: Some("side".to_owned()),
            backlog_selected_line: Some(3),
            backlog_scroll: Some(2),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);

    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.backlog_selected_line, 3);
    assert_eq!(app.backlog_scroll, 2);
}

#[test]
fn workspace_restore_keeps_existing_backlog_detail_and_skips_missing_item() {
    let (_temp, root) = temp_root();
    let item = add_backlog_item(
        &root,
        "Persisted backlog detail".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let missing = uuid::Uuid::new_v4();
    save_tui_state(
        &root,
        TuiState {
            focus_pane: Some("main".to_owned()),
            active_pane_id: Some(4),
            active_tab_id: Some(12),
            tabs: vec![
                WorkspaceTabState {
                    id: 12,
                    kind: WorkspaceTabKindState::BacklogDetail {
                        item_id: item.id,
                        scroll: 7,
                    },
                },
                WorkspaceTabState {
                    id: 13,
                    kind: WorkspaceTabKindState::BacklogDetail {
                        item_id: missing,
                        scroll: 3,
                    },
                },
            ],
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 4,
                tab_ids: vec![12, 13],
                active: 0,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab))
            if tab.item_id == item.id
                && tab.title == "Persisted backlog detail"
                && tab.scroll == 7
    ));
    assert!(!app.tabs.iter().any(
        |tab| matches!(&tab.kind, MainTabKind::BacklogDetail(detail) if detail.item_id == missing)
    ));
    let state = capture_tui_state(&app);
    assert!(state.tabs.iter().any(|tab| matches!(
        &tab.kind,
        WorkspaceTabKindState::BacklogDetail { item_id, scroll }
            if *item_id == item.id && *scroll == 7
    )));
    assert!(!state.tabs.iter().any(|tab| matches!(
        &tab.kind,
        WorkspaceTabKindState::BacklogDetail { item_id, .. } if *item_id == missing
    )));
}

#[test]
fn workspace_restore_keeps_only_contained_existing_file_tabs() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    let good = root.join("src").join("good.md");
    fs::write(&good, "# Good\n").unwrap();

    let (_outside_temp, outside) = temp_root();
    let outside_file = outside.join("secret.md");
    fs::write(&outside_file, "# Secret\n").unwrap();
    let symlink_escape_active = create_dir_symlink_if_supported(&outside, &root.join("linked"));

    let mut tabs = vec![
        WorkspaceTabState {
            id: 1,
            kind: WorkspaceTabKindState::Core {
                view: "dashboard".to_owned(),
            },
        },
        WorkspaceTabState {
            id: 2,
            kind: WorkspaceTabKindState::File {
                path: "src/good.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
        WorkspaceTabState {
            id: 3,
            kind: WorkspaceTabKindState::File {
                path: "src/missing.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
        WorkspaceTabState {
            id: 4,
            kind: WorkspaceTabKindState::File {
                path: "../outside/secret.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
        WorkspaceTabState {
            id: 5,
            kind: WorkspaceTabKindState::File {
                path: outside_file.to_string(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        },
    ];
    if symlink_escape_active {
        tabs.push(WorkspaceTabState {
            id: 6,
            kind: WorkspaceTabKindState::File {
                path: "linked/secret.md".to_owned(),
                view_mode: None,
                scroll: 0,
                horizontal_scroll: 0,
            },
        });
    }
    let tab_ids = tabs.iter().map(|tab| tab.id).collect::<Vec<_>>();
    save_tui_state(
        &root,
        TuiState {
            focus_pane: Some("main".to_owned()),
            active_pane_id: Some(7),
            active_tab_id: Some(2),
            tabs,
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 7,
                tab_ids,
                active: 1,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);
    assert!(!app.shared_composer_expanded);
    let file_paths = app
        .tabs
        .iter()
        .filter_map(|tab| match &tab.kind {
            MainTabKind::File(file) => Some(file.path.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(file_paths.len(), 1);
    assert_same_path(&file_paths[0], &good);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(file)) if file.title == "src/good.md"
    ));
}

#[test]
fn workspace_restore_drops_unsafe_git_diff_paths() {
    let (_temp, root) = temp_git_root();
    let (_outside_temp, outside) = temp_root();
    fs::write(outside.join("secret.txt"), "secret\n").unwrap();
    let symlink_escape_active = create_dir_symlink_if_supported(&outside, &root.join("linked"));
    let absolute_tracked = root.join("tracked.txt").to_string();
    let commit = crate::git::run_git_at(&root, ["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();

    let mut tabs = vec![
        workspace_worktree_diff_tab(2, &absolute_tracked, None, "unstaged"),
        workspace_worktree_diff_tab(3, "../tracked.txt", None, "unstaged"),
        workspace_commit_diff_tab(4, &commit, None, &absolute_tracked, None, "modified"),
        workspace_commit_diff_tab(5, &commit, None, "../tracked.txt", None, "modified"),
        workspace_worktree_diff_tab(6, "tracked.txt", None, "unstaged"),
    ];
    if symlink_escape_active {
        tabs.push(workspace_worktree_diff_tab(
            7,
            "linked/secret.txt",
            None,
            "unstaged",
        ));
        tabs.push(workspace_commit_diff_tab(
            8,
            &commit,
            None,
            "linked/secret.txt",
            None,
            "modified",
        ));
    }
    save_workspace_tabs(&root, tabs, 6);

    let app = test_app(root);
    let diffs = git_diff_tabs(&app);

    assert_eq!(diffs.len(), 1);
    assert!(matches!(
        &diffs[0].target,
        GitDiffTarget::Worktree(entry)
            if entry.path == "tracked.txt" && entry.old_path.is_none()
    ));
}

#[test]
fn workspace_restore_drops_git_diff_tabs_with_unsafe_old_path() {
    let (_temp, root) = temp_git_root();
    let absolute_tracked = root.join("tracked.txt").to_string();
    let commit = crate::git::run_git_at(&root, ["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();

    save_workspace_tabs(
        &root,
        vec![
            workspace_worktree_diff_tab(2, "tracked.txt", Some("../tracked.txt"), "renamed"),
            workspace_commit_diff_tab(
                3,
                &commit,
                None,
                "tracked.txt",
                Some(&absolute_tracked),
                "renamed",
            ),
            workspace_worktree_diff_tab(4, "tracked.txt", None, "unstaged"),
        ],
        4,
    );

    let app = test_app(root);
    let diffs = git_diff_tabs(&app);

    assert_eq!(diffs.len(), 1);
    assert!(matches!(
        &diffs[0].target,
        GitDiffTarget::Worktree(entry)
            if entry.path == "tracked.txt" && entry.old_path.is_none()
    ));
}

#[test]
fn workspace_restore_renamed_git_diffs_without_old_path_use_path_fallback() {
    let (_temp, root) = temp_git_root();
    let parent = crate::git::run_git_at(&root, ["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();
    fs::write(root.join("tracked.txt"), "committed\n").unwrap();
    commit_all(&root, "tracked change");
    let commit = crate::git::run_git_at(&root, ["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();

    save_workspace_tabs(
        &root,
        vec![
            workspace_worktree_diff_tab(2, "tracked.txt", None, "renamed"),
            workspace_commit_diff_tab(3, &commit, Some(&parent), "tracked.txt", None, "renamed"),
        ],
        2,
    );

    let mut app = test_app(root);
    finish_diff_loads(&mut app);
    let diffs = git_diff_tabs(&app);

    assert_eq!(diffs.len(), 2);
    for diff in diffs {
        let GitDiffContent::Diff(document) = &diff.content else {
            panic!("expected restored diff document, got {:?}", diff.content);
        };
        match &diff.target {
            GitDiffTarget::Worktree(entry) => {
                assert_eq!(entry.path, "tracked.txt");
                assert_eq!(entry.old_path, None);
                assert_side_text(document, DiffSideForTest::Left, &["committed"]);
                assert_side_text(document, DiffSideForTest::Right, &["committed"]);
            }
            GitDiffTarget::CommitFile(file) => {
                assert_eq!(file.path, "tracked.txt");
                assert_eq!(file.old_path, None);
                assert_side_text(document, DiffSideForTest::Left, &["base"]);
                assert_side_text(document, DiffSideForTest::Right, &["committed"]);
            }
            GitDiffTarget::Saved(_) | GitDiffTarget::AgentWorktree(_) => {
                panic!("agent diff tabs should not be restored")
            }
        }
    }
}

#[test]
fn workspace_restore_preserves_split_focus_and_injects_dashboard_passively() {
    let (_temp, root) = temp_root();
    let file_path = root.join("notes.md");
    fs::write(&file_path, "# Notes\n").unwrap();
    save_tui_state(
        &root,
        TuiState {
            focus_pane: Some("main".to_owned()),
            active_pane_id: Some(2),
            active_tab_id: Some(11),
            next_tab_id: Some(20),
            next_pane_id: Some(5),
            tabs: vec![
                WorkspaceTabState {
                    id: 10,
                    kind: WorkspaceTabKindState::Core {
                        view: "settings".to_owned(),
                    },
                },
                WorkspaceTabState {
                    id: 11,
                    kind: WorkspaceTabKindState::File {
                        path: "notes.md".to_owned(),
                        view_mode: Some("preview".to_owned()),
                        scroll: 4,
                        horizontal_scroll: 2,
                    },
                },
            ],
            pane_tree: Some(WorkspacePaneNode::Split {
                axis: "horizontal".to_owned(),
                first: Box::new(WorkspacePaneNode::Leaf {
                    id: 1,
                    tab_ids: vec![10],
                    active: 0,
                    tab_scroll: 0,
                }),
                second: Box::new(WorkspacePaneNode::Leaf {
                    id: 2,
                    tab_ids: vec![11],
                    active: 0,
                    tab_scroll: 0,
                }),
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);
    let dashboard_tabs = app
        .tabs
        .iter()
        .filter(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        .count();
    let dashboard_tab_id = app
        .tabs
        .iter()
        .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        .map(|tab| tab.id)
        .unwrap();

    assert_eq!(dashboard_tabs, 1);
    assert!(app.pane_tree.pane_for_tab(dashboard_tab_id).is_some());
    assert_eq!(app.active_pane_id, 2);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(file))
            if file.path.ends_with("notes.md")
                && file.view_mode == FileViewMode::Preview
                && file.scroll == 4
                && file.horizontal_scroll == 2
    ));
    assert_eq!(app.next_tab_id, 21);
    assert_eq!(app.next_pane_id, 5);
}

#[test]
fn workspace_restore_resets_whole_state_for_legacy_core_identifiers() {
    let (_temp, root) = temp_root();
    let stale_task_id = uuid::Uuid::new_v4();
    save_tui_state(
        &root,
        TuiState {
            active_tab_id: Some(30),
            tabs: vec![
                WorkspaceTabState {
                    id: 28,
                    kind: WorkspaceTabKindState::Core {
                        view: "runs".to_owned(),
                    },
                },
                WorkspaceTabState {
                    id: 29,
                    kind: WorkspaceTabKindState::Core {
                        view: "recent_tasks".to_owned(),
                    },
                },
                WorkspaceTabState {
                    id: 30,
                    kind: WorkspaceTabKindState::Task {
                        history: None,
                        task_id: stale_task_id,
                        scroll: 5,
                        output_scroll: 6,
                        output_focus: Some("list".to_owned()),
                        selected_output: 3,
                        selected_output_key: Some(WorkspaceTaskOutputSelectionKey::File {
                            path: "missing.json".to_owned(),
                        }),
                        expanded_output_steps: BTreeSet::from(["exec:1".to_owned()]),
                    },
                },
            ],
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 9,
                tab_ids: vec![28, 29, 30, 999],
                active: 2,
                tab_scroll: 3,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();

    let app = test_app(root);

    assert_eq!(app.active_pane_id, 1);
    assert_eq!(app.tabs.len(), 1);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn workspace_restore_expanded_task_tab_with_large_transcript_keeps_input_responsive() {
    let (_temp, root) = temp_root();
    let step_ids = ["plan", "implement", "tests", "review", "git"];
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = step_ids
        .iter()
        .map(|step_id| StepTaskMetadata {
            id: (*step_id).to_owned(),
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
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: None,
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        })
        .collect();
    record_test_step_executions(&mut metadata);
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    write_test_latest_execution_transcript(&store, &"restored transcript line\n".repeat(250_000));
    let expanded_output_steps = (1..=step_ids.len())
        .map(|sequence| format!("exec:{sequence}"))
        .collect::<BTreeSet<_>>();
    save_tui_state(
        &root,
        TuiState {
            active_tab_id: Some(40),
            tabs: vec![WorkspaceTabState {
                id: 40,
                kind: WorkspaceTabKindState::Task {
                    history: None,
                    task_id,
                    scroll: 0,
                    output_scroll: 0,
                    output_focus: Some("content".to_owned()),
                    selected_output: 0,
                    selected_output_key: Some(WorkspaceTaskOutputSelectionKey::LiveTranscript {
                        step_id: "git".to_owned(),
                    }),
                    expanded_output_steps,
                },
            }],
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 1,
                tab_ids: vec![40],
                active: 0,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();
    let (app_tx, log_tx) = test_channels();

    save_tui_onboarding_marker_config(&root, false, "2026-06-30T00:00:00Z").unwrap();
    let startup = Instant::now();
    let mut app = TuiApp::new(root).unwrap();
    let startup_elapsed = startup.elapsed();

    assert!(
        startup_elapsed < Duration::from_secs(2),
        "restored expanded task tab startup took {startup_elapsed:?}"
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(!app.shared_composer_expanded);
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();

    let typing_events = "responsive"
        .chars()
        .map(|ch| Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)))
        .collect::<Vec<_>>();
    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, typing_events, Instant::now())
        .unwrap();

    assert_eq!(app.composer.prompt, "responsive");
}

#[test]
fn transient_composer_prompt_batches_skip_workspace_state_persist() {
    let cases: Vec<(&str, Vec<Event>, Option<&str>)> = vec![
        (
            "character",
            vec![Event::Key(KeyEvent::new(
                KeyCode::Char('x'),
                KeyModifiers::NONE,
            ))],
            None,
        ),
        ("paste", vec![Event::Paste("pasted text".to_owned())], None),
        (
            "newline shortcut",
            vec![Event::Key(KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::SHIFT,
            ))],
            None,
        ),
        (
            "backspace",
            vec![Event::Key(KeyEvent::new(
                KeyCode::Backspace,
                KeyModifiers::NONE,
            ))],
            Some("draft"),
        ),
        (
            "cursor movement",
            vec![
                Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)),
                Event::Key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)),
            ],
            Some("draft"),
        ),
        (
            "history recall",
            vec![Event::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))],
            None,
        ),
    ];

    for (label, events, prompt) in cases {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        if let Some(prompt) = prompt {
            app.composer.set_prompt(prompt.to_owned());
        }
        app.composer.prompt_history = vec!["previous prompt".to_owned()];
        app.last_tui_state_snapshot = None;

        handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, events, Instant::now())
            .unwrap();

        assert!(
            app.last_tui_state_snapshot.is_none(),
            "{label} should not capture workspace state"
        );
        assert!(
            !tui_state_path(&root).exists(),
            "{label} should not write workspace state"
        );
    }
}

#[test]
fn completion_prompt_typing_batches_skip_workspace_state_persist() {
    for completion_kind in ["slash", "file"] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        match completion_kind {
            "slash" => {
                app.composer.set_prompt("/g".to_owned());
                app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });
            }
            "file" => {
                app.composer.set_prompt("@sr".to_owned());
                app.composer.file_completion = Some(FileMentionCompletion {
                    selected: 0,
                    token_start: 0,
                    token_end: app.composer.prompt.len(),
                    matches: Vec::new(),
                });
            }
            _ => unreachable!(),
        }
        app.last_tui_state_snapshot = None;

        handle_terminal_event_batch_direct(
            &mut app,
            &app_tx,
            &log_tx,
            vec![Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::NONE,
            ))],
            Instant::now(),
        )
        .unwrap();

        assert!(
            app.last_tui_state_snapshot.is_none(),
            "{completion_kind} completion typing should not capture workspace state"
        );
        assert!(
            !tui_state_path(&root).exists(),
            "{completion_kind} completion typing should not write workspace state"
        );
    }
}

#[test]
fn non_transient_composer_tab_batch_persists_workspace_state() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.last_tui_state_snapshot = None;

    handle_terminal_event_batch_direct(
        &mut app,
        &app_tx,
        &log_tx,
        vec![Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))],
        Instant::now(),
    )
    .unwrap();

    assert!(app.last_tui_state_snapshot.is_some());
    assert!(tui_state_path(&root).exists());
}

#[test]
fn copy_reply_legacy_compactions_and_stale_publication() {
    use crate::tui::{ReplyMarker, codex_session_log_paths, reply::ResolvedReply};
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let paths = codex_session_log_paths(&root).unwrap();
    let path = paths.markdown;
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "saved".into(),
        root.clone(),
        Some(path.clone()),
        vec![paths.jsonl],
        vec![],
        id,
    );
    let mut log = String::new();
    for generation in 1..=3 {
        let i = record.push_running_turn(None, None);
        record.mark_turn_running(Some(i), generation);
        let mut options = codex_launch_options("ask");
        options.compact = generation > 1;
        if let Some(event) = crate::tui::launch_prompt_marker(generation, &options) {
            log += &encode_transcript_event(&event).unwrap();
            log += &encode_transcript_event(
                &TranscriptEvent::tool_output(
                    Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
                    None,
                    "saved answer",
                )
                .with_item_id(Some("key".into()))
                .with_status(Some("0".into())),
            )
            .unwrap();
        } else {
            log +=
                &encode_transcript_event(&TranscriptEvent::agent("\n\nCompaction unconfirmed\n\n"))
                    .unwrap();
        }
        record.turns.last_mut().unwrap().acp_launch = Some(options);
        record.mark_terminal(InteractiveSessionStatus::Completed);
    }
    fs::write(&path, &log).unwrap();
    let request = uuid::Uuid::new_v4();
    let load =
        |record: &InteractiveSessionRecord| ResolvedReply::load(request, 3, &root, &path, record);
    let reply = load(&record).unwrap();
    assert_eq!(&*reply.text, "saved answer");
    assert_eq!(fs::read_to_string(&path).unwrap(), log);
    record.suppress_reply = true;
    assert!(load(&record).is_none());
    record.suppress_reply = false;
    record.turns[0].reply = Some(ReplyMarker::Empty {});
    assert!(load(&record).is_none());
    record.turns[0].reply = None;
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.session_id = record.id;
    tab.is_draft = false;
    tab.turn_generation = 3;
    tab.reply_request = Some(uuid::Uuid::new_v4());
    app.interactive_sessions.push(record);
    app.publish_reply(id, reply.clone());
    assert!(app.current_reply().is_none());
    app.codex_session_tab_mut_by_id(id).unwrap().reply_request = Some(request);
    app.publish_reply(id, reply);
    assert!(app.current_reply().is_some());
    app.interactive_sessions.last_mut().unwrap().turns[2].status =
        InteractiveSessionTurnStatus::Failed;
    assert!(app.current_reply().is_none());
}

#[test]
fn workspace_restore_chat_loading_and_recovery() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(vec![]);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Plan, 0);
    let id = app.active_pane_tab_id().unwrap();
    app.composer.set_prompt("first".into());
    assert!(!capture_tui_state(&app).tabs.iter().any(|t| t.id == id));
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(!capture_tui_state(&app).tabs.iter().any(|t| t.id == id));
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::AcpLaunchStarted(tokio::sync::oneshot::channel().0),
    );
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    let record = &mut app.interactive_sessions[0];
    let session = record.id;
    record.turns[0].acp_launch.as_mut().unwrap().native_thread = Some("thread".into());
    let answer = encode_transcript_event(&TranscriptEvent::agent("saved answer")).unwrap();
    fs::write(record.transcript_path.as_ref().unwrap(), answer).unwrap();
    save_interactive_session(&root, record).unwrap();
    app.focus_pane = FocusPane::Composer;
    app.composer.set_prompt("discard me".into());
    app.close_active_tab();
    assert!(app.confirmation.is_some());
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    drop(app);

    let app = test_app(root.clone());
    assert_eq!(app.active_pane_tab_id(), Some(id));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(
        app.interactive_sessions[0].status,
        InteractiveSessionStatus::Killed
    );
    assert_eq!(
        app.focused_chat().unwrap().thread_id.as_deref(),
        Some("thread")
    );
    assert!(app.composer.prompt.is_empty());
    assert!(app.confirmation.is_none());
    assert!(app.focused_chat().unwrap().history_request.is_some());
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    drop(app);

    let mut app = test_app(root.clone());
    app.captured_chat_launches = Some(vec![]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.start_restored_histories();
    app.composer.interactive_preset = InteractivePreset::Plan;
    app.persist_composer_config();
    for _ in 0..2 {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 120, 30);
        app.handle_key(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
    }
    assert_eq!(app.composer.prompt, "aa");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    app.composer.set_prompt("/fresh".into());
    app.error_message = None;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(
        app.error_message.as_deref(),
        Some("Waiting for transcript validation")
    );
    assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
    assert_eq!(app.composer.prompt, "/fresh");
    app.composer.set_prompt("aa".into());
    let message = rx.blocking_recv().unwrap();
    app.handle_tui_message_with_sender(message, &tx);
    assert!(
        app.focused_chat().unwrap().history.is_some(),
        "{:?}",
        app.error_message
    );
    assert_eq!(app.composer.prompt, "aa");
    assert_eq!(
        load_interactive_sessions(&root).unwrap()[0]
            .composer_settings
            .as_ref()
            .unwrap()
            .0,
        InteractivePreset::Plan
    );
    let count = app.tabs.len();
    app.open_interactive_session_card(session);
    assert_eq!(app.tabs.len(), count);
    let transcript = app.interactive_sessions[0].transcript_path.clone().unwrap();
    app.clear_chat_in_place();
    assert!(
        !capture_tui_state(&app)
            .tabs
            .iter()
            .any(|t| matches!(t.kind, WorkspaceTabKindState::Chat { .. }))
    );
    drop(app);

    fs::write(transcript, "<!-- forgra:transcript-v2 {} -->").unwrap();
    let metadata = interactive_session_metadata_path(&root, session);
    let before = fs::read(&metadata).unwrap();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.start_restored_histories();
    app.composer.set_prompt("keep this".into());
    app.composer.interactive_preset = InteractivePreset::Default;
    app.persist_composer_config();
    assert_eq!(fs::read(&metadata).unwrap(), before);
    app.handle_tui_message_with_sender(rx.blocking_recv().unwrap(), &tx);
    assert!(app.focused_chat().unwrap().history_error.is_some());
    assert_eq!(app.composer.prompt, "keep this");
    app.persist_composer_config();
    app.composer.set_prompt(String::new());
    app.close_active_tab();
    assert!(app.tab_by_id(id).is_none());
    assert_eq!(fs::read(metadata).unwrap(), before);
}

#[test]
fn workspace_restore_chat_nested_ask_and_passive() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    app.continue_ask(task);
    let key = app.focused_chat().unwrap().ask.unwrap();
    let mut saved = key.load(&root).unwrap().unwrap();
    saved.ask.as_mut().unwrap().thread_id = Some("thread".into());
    save_interactive_session(&root, &saved).unwrap();
    let mut tabs = vec![
        WorkspaceTabState {
            id: 1,
            kind: WorkspaceTabKindState::Core {
                view: "dashboard".into(),
            },
        },
        WorkspaceTabState {
            id: 2,
            kind: WorkspaceTabKindState::Ask {
                task_id: task,
                sequence: key.sequence,
            },
        },
        WorkspaceTabState {
            id: 3,
            kind: WorkspaceTabKindState::Chat {
                session_id: uuid::Uuid::new_v4(),
            },
        },
    ];
    let dir = forgra_root(&root).join(crate::tui::codex_session::CODEX_SESSION_LOG_DIR);
    fs::create_dir_all(&dir).unwrap();
    for (id, harness, status) in [
        (
            4,
            InteractiveHarness::Antigravity,
            InteractiveSessionStatus::Completed,
        ),
        (
            5,
            InteractiveHarness::OpenCode,
            InteractiveSessionStatus::Failed,
        ),
        (
            6,
            InteractiveHarness::Codex,
            InteractiveSessionStatus::Killed,
        ),
    ] {
        let path = dir.join(format!("{id}.md"));
        fs::write(
            &path,
            encode_transcript_event(&TranscriptEvent::agent("reply")).unwrap(),
        )
        .unwrap();
        let mut record = InteractiveSessionRecord::new(
            harness,
            "saved".into(),
            root.clone(),
            Some(path),
            vec![dir.join(format!("{id}.jsonl"))],
            vec![],
            id,
        );
        record.mark_terminal(status);
        if harness == InteractiveHarness::Codex {
            record.log_paths.clear();
        }
        save_interactive_session(&root, &record).unwrap();
        if harness.is_acp() {
            let path =
                interactive_session_metadata_path(&root, record.id).with_file_name("acp.json");
            crate::artifacts::write_json(
                path,
                &json!({
                    "provider": harness.harness_kind(),
                    "session_id": format!("provider-{id}"),
                    "cwd": root,
                }),
            )
            .unwrap();
        }
        tabs.push(WorkspaceTabState {
            id,
            kind: WorkspaceTabKindState::Chat {
                session_id: record.id,
            },
        });
    }
    let leaf = |id, tab_ids, active| {
        Box::new(WorkspacePaneNode::Leaf {
            id,
            tab_ids,
            active,
            tab_scroll: 0,
        })
    };
    let state = TuiState {
        tabs,
        active_pane_id: Some(2),
        focus_pane: Some("composer".into()),
        pane_tree: Some(WorkspacePaneNode::Split {
            axis: "horizontal".into(),
            first: leaf(1, vec![1, 4], 1),
            second: Box::new(WorkspacePaneNode::Split {
                axis: "vertical".into(),
                first: leaf(2, vec![3, 2, 5], 1),
                second: leaf(3, vec![6], 0),
            }),
        }),
        ..Default::default()
    };
    save_tui_state(&root, state.clone()).unwrap();
    let path = key.dir(&root).join("session.json");
    let original = fs::read(&path).unwrap();
    let passive = TuiApp::new(root.clone()).unwrap();
    assert!(!passive.owns_workspace());
    assert!(passive.focused_chat().unwrap().transcript_only);
    assert!(codex_session_tab_ref(&passive, 4).transcript_only);
    drop(passive);
    assert_eq!(original, fs::read(path).unwrap());
    assert_eq!(load_tui_state(&root).0.tabs, state.tabs);
    drop(app);
    let mut app = test_app(root.clone());
    assert_eq!(app.pane_tree.leaf_count(), 3);
    assert_eq!(app.active_pane_tab_id(), Some(2));
    assert_eq!(app.focused_chat().unwrap().ask, Some(key));
    assert!(!app.focused_chat().unwrap().transcript_only);
    assert_eq!(app.pane_tree.tab_id_for_pane(1), Some(4));
    assert!(app.tab_by_id(3).is_none());
    for id in [4, 5] {
        let chat = codex_session_tab_ref(&app, id);
        assert!(!chat.transcript_only);
        assert_eq!(chat.thread_id, Some(format!("provider-{id}")));
    }
    assert!(codex_session_tab_ref(&app, 6).transcript_only);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.start_restored_histories();
    app.activate_tab_by_id(4);
    app.close_tab_by_id(5);
    for expected in [2, 4, 6, 5] {
        let message = rx.blocking_recv().unwrap();
        assert!(matches!(&message, TuiMessage::ChatHistory(_, id, _) if *id == expected));
        app.handle_tui_message_with_sender(message, &tx);
    }
    assert_eq!(app.active_pane_tab_id(), Some(4));
    assert!(codex_session_tab_ref(&app, 2).history.is_some());
    assert!(codex_session_tab_ref(&app, 6).history.is_some());
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    drop(app);
    let app = test_app(root.clone());
    assert!(app.tab_by_id(5).is_none());
    assert_eq!(app.active_pane_tab_id(), Some(4));
    assert!(codex_session_tab_ref(&app, 6).transcript_only);
    let id = codex_session_tab_ref(&app, 4).session_id;
    drop(app);
    for (provider, cwd) in [
        (HarnessKind::OpenCode, root.clone()),
        (HarnessKind::Antigravity, root.join("elsewhere")),
    ] {
        crate::artifacts::write_json(
            interactive_session_metadata_path(&root, id).with_file_name("acp.json"),
            &json!({"provider": provider, "session_id": "provider-4", "cwd": cwd}),
        )
        .unwrap();
        let app = test_app(root.clone());
        assert!(codex_session_tab_ref(&app, 4).transcript_only);
    }
}

#[test]
fn workspace_restore_chat_ask_requires_matching_acp_session() {
    let (_temp, root) = temp_root();
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    let store = ArtifactStore::open(&root, task).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.steps[0].harness = Some(HarnessKind::Antigravity);
    store.replace_metadata(&metadata).unwrap();
    let mut app = test_app(root.clone());
    app.continue_ask(task);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    record.ask.as_mut().unwrap().thread_id = Some("saved".into());
    save_interactive_session(&root, &record).unwrap();
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    drop(app);

    let app = test_app(root.clone());
    assert!(app.focused_chat().unwrap().transcript_only);
    drop(app);
    for id in ["other", "saved"] {
        crate::artifacts::write_json(
            key.dir(&root).join("acp.json"),
            &json!({"session_id": id, "cwd": root}),
        )
        .unwrap();
        let app = test_app(root.clone());
        assert_eq!(app.focused_chat().unwrap().transcript_only, id != "saved");
    }
}

#[test]
fn workspace_restore_chat_before_first_ask_metadata_write() {
    let (_temp, root) = temp_root();
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    let mut app = test_app(root.clone());
    app.continue_ask(task);
    let key = app.focused_ask().unwrap();
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    drop(app);
    fs::remove_file(key.dir(&root).join("session.json")).unwrap();

    let mut app = test_app(root.clone());
    assert_eq!(app.focused_ask(), Some(key));
    assert!(app.focused_chat().unwrap().transcript_only);
    assert!(key.load(&root).unwrap().is_none());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    app.start_restored_histories();
    app.handle_tui_message_with_sender(rx.blocking_recv().unwrap(), &tx);
    assert!(app.focused_chat().unwrap().history.is_some());
    assert!(key.load(&root).unwrap().is_some());
    drop(app);
    let app = test_app(root);
    assert!(app.focused_chat().unwrap().transcript_only);
}

#[test]
fn workspace_restore_chat_defers_ask_recovery_and_validation() {
    let (_temp, root) = temp_root();
    let (task, _) = write_completed_ask_task(&root, "ask", "question", "answer");
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.continue_ask(task);
    let key = app.focused_ask().unwrap();
    let mut record = key.load(&root).unwrap().unwrap();
    record.ask.as_mut().unwrap().thread_id = Some("thread".into());
    app.focus_pane = FocusPane::Composer;
    record.push_running_turn(None, None);
    save_interactive_session(&root, &record).unwrap();
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    drop(app);

    let mut app = TuiApp::new(root.clone()).unwrap();
    assert!(key.load(&root).unwrap().unwrap().status.is_running());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    assert!(app.focused_chat().unwrap().restoring_history);
    let generation = app.task_dashboard_projection.requested_generation();
    app.interactive_session_header_usage(record.id, 100);
    assert!(!app.interactive_session_usage_cache.is_empty());
    app.start_restored_histories();
    app.handle_tui_message_with_sender(rx.blocking_recv().unwrap(), &tx);
    assert!(app.interactive_session_usage_cache.is_empty());
    assert_ne!(
        generation,
        app.task_dashboard_projection.requested_generation()
    );
    assert_eq!(app.focused_ask(), Some(key));
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert!(!app.focused_chat().unwrap().transcript_only);
    assert_eq!(
        app.asks_for_task(task).next().unwrap().status,
        InteractiveSessionStatus::Killed
    );
    drop(app);

    let path = ArtifactStore::open(&root, task)
        .unwrap()
        .step_transcript_path("ask");
    fs::write(path, "<!-- forgra:transcript-v2 {} -->").unwrap();
    let mut app = TuiApp::new(root).unwrap();
    assert_eq!(app.focused_ask(), Some(key));
    app.runtime_tx = Some(tx.clone());
    assert!(app.focused_chat().unwrap().restoring_history);
    assert!(app.asks_for_task(task).next().is_some());
    app.start_restored_histories();
    app.handle_tui_message_with_sender(rx.blocking_recv().unwrap(), &tx);
    assert!(app.focused_ask().is_none());
}

#[test]
fn workspace_restore_chat_skips_unsupported_transcript_without_rewriting_it() {
    let (_temp, root) = temp_root();
    let dir = forgra_root(&root).join(crate::tui::codex_session::CODEX_SESSION_LOG_DIR);
    fs::create_dir_all(&dir).unwrap();
    let transcript = dir.join("unsupported.md");
    let legacy = "<!-- forgra:transcript-v2 {} -->";
    fs::write(&transcript, legacy).unwrap();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "legacy".into(),
        root.clone(),
        Some(transcript.clone()),
        vec![dir.join("unsupported.jsonl")],
        vec![],
        99,
    );
    record.mark_terminal(InteractiveSessionStatus::Completed);
    save_interactive_session(&root, &record).unwrap();
    let metadata = interactive_session_metadata_path(&root, record.id);
    let before = fs::read(&metadata).unwrap();
    save_workspace_tabs(
        &root,
        vec![WorkspaceTabState {
            id: 8,
            kind: WorkspaceTabKindState::Chat {
                session_id: record.id,
            },
        }],
        8,
    );
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    assert!(app.tab_by_id(8).is_some());
    app.start_restored_histories();
    app.handle_tui_message_with_sender(rx.blocking_recv().unwrap(), &tx);
    assert!(app.tab_by_id(8).is_none());
    assert!(app.error_message.is_none());
    assert_eq!(fs::read(metadata).unwrap(), before);
    assert_eq!(fs::read_to_string(transcript).unwrap(), legacy);
}

#[test]
fn workspace_state_persists_only_durable_tabs_and_pruned_panes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let durable_path = root.join("README.md");
    fs::write(&durable_path, "# Readme\n").unwrap();
    app.open_file_tab(durable_path.clone());
    let durable_id = app.active_tab_id().unwrap();
    app.push_tab(MainTabKind::ActiveTask(active_task_tab(
        Some(1),
        "plan_implement_review".to_owned(),
        None,
    )));
    app.push_tab(MainTabKind::Process(Box::new(process_stub(
        &root, "terminal",
    ))));
    app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));

    let state = capture_tui_state(&app);
    let persisted_tab_ids = state.tabs.iter().map(|tab| tab.id).collect::<BTreeSet<_>>();

    assert_eq!(state.tabs.len(), 2);
    assert!(state.tabs.iter().any(
        |tab| matches!(tab.kind, WorkspaceTabKindState::Core { ref view } if view == "dashboard")
    ));
    assert!(state
        .tabs
        .iter()
        .any(|tab| matches!(tab.kind, WorkspaceTabKindState::File { ref path, .. } if path == "README.md")));
    assert!(persisted_tab_ids.contains(&durable_id));
    assert_workspace_panes_reference_only(&state.pane_tree, &persisted_tab_ids);
}

#[test]
fn preview_tab_render_keep_close_and_restore() {
    let (_temp, root) = temp_root();
    let path = root.join("日本語-long-document.md");
    fs::write(&path, "# Title\n".repeat(40)).unwrap();
    let mut app = test_app(root.clone());
    app.open_file_with_mode(path.clone(), TabOpenMode::Preview);
    let id = app.active_tab_id().unwrap();
    for width in [120, 120, 30] {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, width, 20);
        let hit = app.layout.tab_hits.iter().find(|h| h.id == id).unwrap();
        let y = app.layout.pane_hits[0].tab_strip.y;
        let marker = &buffer[(hit.x_start + 1, y)];
        assert_eq!(marker.symbol(), "~");
        assert!(marker.modifier.contains(Modifier::ITALIC));
        let close = &buffer[(hit.close_x, y)];
        assert_eq!(close.symbol(), "x");
        assert!(!close.modifier.contains(Modifier::ITALIC));
    }
    let hit = app
        .layout
        .tab_hits
        .iter()
        .find(|h| h.id == id)
        .unwrap()
        .clone();
    let y = app.layout.pane_hits[0].tab_strip.y;
    app.handle_tab_strip_mouse_down(hit.close_x, y);
    assert!(app.tab_by_id(id).is_none());

    app.open_file_with_mode(path, TabOpenMode::Preview);
    let kept = app.active_tab_id().unwrap();
    render_to_text(&mut app, 120, 20);
    let x = app
        .layout
        .tab_hits
        .iter()
        .find(|h| h.id == kept)
        .unwrap()
        .x_start
        + 2;
    let y = app.layout.pane_hits[0].tab_strip.y;
    let MainTabKind::File(file) = &mut app.tab_mut_by_id(kept).unwrap().kind else {
        panic!()
    };
    file.scroll = 7;
    file.view_mode = FileViewMode::Source;
    app.handle_tab_strip_mouse_down(x, y);
    assert!(app.tab_by_id(kept).unwrap().preview);
    app.handle_tab_strip_mouse_down(x, y);
    assert!(!app.tab_by_id(kept).unwrap().preview);
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::File(f)) if f.scroll == 7 && f.view_mode == FileViewMode::Source)
    );
    let other = root.join("other.txt");
    fs::write(&other, "other").unwrap();
    app.open_file_with_mode(other, TabOpenMode::Preview);
    let transient = app.active_tab_id().unwrap();
    save_tui_state(&root, capture_tui_state(&app)).unwrap();
    let restored = test_app(root);
    assert!(restored.tab_by_id(kept).is_some());
    assert!(restored.tab_by_id(transient).is_none());
}

#[test]
fn redraw_recovery_frame_success_syncs_terminal_title_only_after_repaint() {
    use super::super::terminal::draw_console_frame;
    use RecordingBackendCall::*;
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.terminal_focused = true;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    app.recent_tasks = vec![dashboard_recent_task(
        &app.base_dir,
        "redraw",
        TaskStatus::Completed,
    )];
    let mut terminal = Terminal::new(RecordingBackend::new(100, 24)).unwrap();
    let viewport = || Ok(Rect::new(0, 0, 100, 24));
    let mut emitter = TerminalTitleEmitter::default();
    let mut written = Vec::new();
    let mut draw =
        |terminal: &mut Terminal<RecordingBackend>, repaint, written: &mut Vec<String>| {
            draw_console_frame(terminal, &mut app, repaint, viewport)?;
            emitter.sync(app.terminal_title_counts, |title| {
                written.push(title.to_owned());
                Ok(())
            })
        };

    terminal.backend_mut().fail_next = Some(Draw);
    let error = draw(&mut terminal, false, &mut written).unwrap_err();
    assert!(error.to_string().contains("draw and flush"), "{error:#}");
    assert!(
        written.is_empty(),
        "a failed initial draw must not synchronize the terminal title"
    );
    assert!(
        terminal
            .backend()
            .calls()
            .iter()
            .all(|call| *call != ShowCursor)
    );

    // A successful recovery repaint permits the initial title write and still
    // restores the composer cursor.
    terminal.backend_mut().clear().unwrap();
    terminal.backend_mut().clear_calls();
    draw(&mut terminal, true, &mut written).unwrap();
    assert_eq!(written, vec!["Forgra"]);
    emitter
        .sync(app.terminal_title_counts, |_| panic!("duplicate title"))
        .unwrap();

    let cursor = app.cursor_target().unwrap();
    let backend = &terminal.backend().inner;
    assert!(backend.cursor_visible());
    assert_eq!(backend.cursor_position(), cursor);
    let calls = terminal.backend().calls();
    let repaint_flush = calls
        .iter()
        .position(|call| *call == Flush)
        .expect("recovery repaint flush");
    let set_cursor = calls
        .iter()
        .position(|call| matches!(call, SetCursorPosition(_, _)))
        .expect("recovery cursor position");
    let show_cursor = calls
        .iter()
        .position(|call| *call == ShowCursor)
        .expect("recovery cursor visibility");
    assert!(repaint_flush < set_cursor);
    assert!(set_cursor < show_cursor);
}

#[test]
fn redraw_recovery_restores_frame_and_cursor_after_console_failures() {
    use super::super::terminal::draw_console_frame;
    use RecordingBackendCall::*;
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.terminal_focused = true;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    // Use a static card so the empty Dashboard's pulsing logo cannot change mid-comparison.
    app.recent_tasks = vec![dashboard_recent_task(
        &app.base_dir,
        "redraw",
        TaskStatus::Completed,
    )];
    let mut terminal = Terminal::new(RecordingBackend::new(100, 24)).unwrap();
    let viewport = || Ok(Rect::new(0, 0, 100, 24));
    draw_console_frame(&mut terminal, &mut app, false, viewport).unwrap();
    let expected = terminal.backend().inner.buffer().clone();
    let cursor = app.cursor_target().unwrap();

    for (failure, operation) in [
        (None, "measure console viewport"),
        (Some(HideCursor), "hide cursor"),
        (Some(Draw), "draw and flush"),
        (Some(Flush), "draw and flush"),
        (
            Some(SetCursorPosition(cursor.x, cursor.y)),
            "position console cursor",
        ),
        (Some(ShowCursor), "show console cursor"),
    ] {
        terminal.backend_mut().fail_next = failure;
        let error = draw_console_frame(&mut terminal, &mut app, false, || {
            if failure.is_none() {
                return Err(io::Error::from_raw_os_error(1450).into());
            }
            viewport()
        })
        .unwrap_err();
        assert!(error.to_string().contains(operation), "{error:#}");
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().raw_os_error(),
            Some(1450)
        );
        // Simulate lost output even when Ratatui already swapped its buffers.
        terminal.backend_mut().clear().unwrap();
        draw_console_frame(&mut terminal, &mut app, true, viewport).unwrap();
        let backend = &terminal.backend().inner;
        backend.assert_buffer(&expected);
        assert!(backend.cursor_visible());
        assert_eq!(backend.cursor_position(), cursor);
    }
    terminal.backend_mut().inner.resize(86, 20);
    let smaller = Rect::new(0, 0, 86, 20);
    draw_console_frame(&mut terminal, &mut app, false, || Ok(smaller)).unwrap();
    assert_eq!(terminal.get_frame().area(), smaller);
}

#[test]
fn draw_tui_frame_hides_cursor_before_backend_draw_and_restores_composer_cursor() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.terminal_focused = true;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);

    let backend = RecordingBackend::new(100, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    draw_tui_frame(&mut terminal, &mut app).unwrap();

    let calls = terminal.backend().calls();
    let hide_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::HideCursor)
        .expect("hide cursor call");
    let draw_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::Draw)
        .expect("backend draw call");
    let repaint_flush_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::Flush)
        .expect("repaint flush call");
    let show_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::ShowCursor)
        .expect("show cursor call");
    let set_cursor_index = calls
        .iter()
        .position(|call| matches!(call, RecordingBackendCall::SetCursorPosition(_, _)))
        .expect("set cursor position call");
    let flush_index = calls
        .iter()
        .rposition(|call| *call == RecordingBackendCall::Flush)
        .expect("final backend flush call");

    assert!(hide_index < draw_index);
    assert!(draw_index < repaint_flush_index);
    assert!(repaint_flush_index < set_cursor_index);
    assert!(set_cursor_index < show_index);
    assert!(show_index < flush_index);
    assert!(
        calls[..=repaint_flush_index]
            .iter()
            .all(|call| *call != RecordingBackendCall::ShowCursor)
    );
}

#[test]
fn dashboard_card_repaint_keeps_cursor_hidden_until_composer_target_is_restored() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "dashboard-cursor-repaint");
    app.active_tasks.get_mut(&task_key).unwrap().prompt = Some("card before repaint".to_owned());
    app.open_core_tab(MainView::Dashboard);
    app.terminal_focused = true;
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);

    let backend = RecordingBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    draw_tui_frame(&mut terminal, &mut app).unwrap();
    terminal.backend_mut().clear_calls();

    app.active_tasks.get_mut(&task_key).unwrap().prompt = Some("card after repaint".to_owned());
    draw_tui_frame(&mut terminal, &mut app).unwrap();

    let calls = terminal.backend().calls();
    let repaint_flush_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::Flush)
        .expect("repaint flush call");
    let set_cursor_index = calls
        .iter()
        .position(|call| matches!(call, RecordingBackendCall::SetCursorPosition(_, _)))
        .expect("set cursor position call");
    let show_index = calls
        .iter()
        .position(|call| *call == RecordingBackendCall::ShowCursor)
        .expect("show cursor call");

    assert!(repaint_flush_index < set_cursor_index);
    assert!(set_cursor_index < show_index);
    assert!(
        calls[..=repaint_flush_index]
            .iter()
            .all(|call| *call != RecordingBackendCall::ShowCursor)
    );
    assert!(buffer_to_text(terminal.backend().inner.buffer()).contains("card after repaint"));
}

#[test]
fn settings_template_editor_restores_its_registered_cursor_target() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.open_prompt_settings();
    app.focus_pane = FocusPane::Main;
    app.settings.prompts.region = PromptSettingsRegion::Editor;
    app.settings.prompts.draft = "edit".to_owned();
    app.settings.prompts.cursor = app.settings.prompts.draft.chars().count();

    let (_buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 120, 30);
    let editor = app
        .layout
        .prompt_hits
        .iter()
        .find(|hit| hit.kind == PromptHitKind::EditorBody)
        .expect("settings template editor hit");

    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (editor.area.x.saturating_add(4), editor.area.y)
    );
}

#[test]
fn read_only_views_and_non_editable_modals_never_restore_a_cursor_target() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Dashboard);
    app.focus_pane = FocusPane::Main;

    let (_, cursor_visible, _) = render_to_backend_state(&mut app, 100, 20);
    assert!(!cursor_visible);

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    app.confirmation = Some((
        "Keep the cursor hidden?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let (_, cursor_visible, _) = render_to_backend_state(&mut app, 100, 20);
    assert!(!cursor_visible);
}

#[test]
fn review_detached_fresh_failure_restores_read_only_submission() {
    for harness in InteractiveHarness::all() {
        for command in ["/review", "/review inspect changes"] {
            let (_tmp, root) = temp_git_root();
            let (mut app, tx, logs) = test_app_with_channels(root);
            app.captured_chat_launches = Some(vec![]);
            app.open_chat_draft(harness, InteractivePreset::Default, 0);
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            let submit = |app: &mut TuiApp| {
                app.handle_key(enter, &tx, &logs).unwrap();
                if app.review_picker.is_some() {
                    app.handle_key(enter, &tx, &logs).unwrap();
                }
            };
            let explicit = (harness == InteractiveHarness::Codex && command != "/review")
                .then(|| "xhigh".to_owned());
            app.composer.active_target_config_mut().effort = explicit.clone();
            app.composer.set_prompt(command.into());
            submit(&mut app);
            let id = app.active_pane_tab_id().unwrap();
            app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
            app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
            app.composer.set_prompt("/fresh".into());
            submit(&mut app);
            let linked = app.active_pane_tab_id().unwrap();
            assert_ne!(linked, id);
            let replay = app.focused_chat().unwrap().session_id;
            app.composer.set_prompt("/review other scope".into());
            submit(&mut app);
            assert_ne!(app.active_pane_tab_id(), Some(linked));
            app.handle_codex_session_event(
                linked,
                CodexSessionEvent::Failed {
                    error: "startup failed".into(),
                },
            );
            app.open_interactive_session_card(replay);
            assert_eq!(app.composer.prompt, command);
            app.focus_pane = FocusPane::Composer;
            submit(&mut app);
            let launches = app.captured_chat_launches.unwrap();
            assert_eq!(launches.len(), 4);
            if harness == InteractiveHarness::Codex {
                for launch in &launches[..2] {
                    assert_eq!(
                        launch.harness_options.effort.as_deref(),
                        Some(explicit.as_deref().unwrap_or("medium"))
                    );
                }
            }
            assert_eq!(launches[3].review, launches[0].review);
            assert_eq!(launches[3].preset, InteractivePreset::Review);
            assert_eq!(
                launches[3].harness_options.codex_sandbox,
                (!matches!(
                    harness,
                    InteractiveHarness::Muse | InteractiveHarness::Claude
                ))
                .then_some(CodexSandboxMode::ReadOnly)
            );
            assert!(launches[3].turn_approval(false).1);
        }
    }
}

#[tokio::test]
async fn review_git_targets_clear_on_final_selection_and_restore_command_on_failure() {
    for harness in InteractiveHarness::all() {
        let (_tmp, root) = writable_chat_root(harness);
        let branch = format!("refs/heads/{}", current_git_branch(&root));
        let head = crate::git::run_git_at(&root, ["rev-parse", "HEAD"]).unwrap();
        let mut app = test_app(root);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(harness, InteractivePreset::Default, 0);
        let key = |app: &mut TuiApp, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                .unwrap()
        };
        app.composer.set_prompt("Original chat".into());
        key(&mut app, KeyCode::Enter);
        for (offset, target) in [
            (1, super::super::ReviewTarget::Base(branch)),
            (2, super::super::ReviewTarget::Commit(head.trim().into())),
        ] {
            let old = app.active_pane_tab_id().unwrap();
            app.handle_codex_session_event(old, CodexSessionEvent::PromptSent);
            app.composer.set_prompt("/review".into());
            key(&mut app, KeyCode::Enter);
            for _ in 0..offset {
                key(&mut app, KeyCode::Down);
            }
            key(&mut app, KeyCode::Enter);
            assert!(render_to_text(&mut app, 110, 32).contains("Loading..."));
            loop {
                let msg = receive_tui_message(&mut rx).await;
                let ready = matches!(msg, TuiMessage::ReviewRows(..));
                app.handle_tui_message(msg);
                if ready {
                    break;
                }
            }
            assert_eq!(app.active_pane_tab_id(), Some(old));
            let screen = render_to_text(&mut app, 110, 32);
            assert!(screen.contains("Filter:"));
            assert!(!screen.contains("Esc to go back"));
            key(&mut app, KeyCode::Enter);
            assert_ne!(app.active_pane_tab_id(), Some(old));
            assert_eq!(
                app.captured_chat_launches
                    .as_ref()
                    .unwrap()
                    .last()
                    .unwrap()
                    .review,
                Some(target)
            );
        }
        let id = app.active_pane_tab_id().unwrap();
        app.handle_codex_session_event(
            id,
            CodexSessionEvent::Failed {
                error: "revision unavailable".into(),
            },
        );
        assert!(app.focused_chat().unwrap().is_draft);
        assert_eq!(app.composer.prompt, "/review");
        assert!(app.review_picker.is_some());
        assert!(render_to_text(&mut app, 130, 32).contains("Recovered review"));
        key(&mut app, KeyCode::Enter);
        let launches = app.captured_chat_launches.unwrap();
        assert_eq!(launches.len(), 4);
        assert_eq!(launches[3].review, launches[2].review);
    }
}

#[test]
fn git_diff_nested_unicode_mixed_staging_history_and_restore() {
    let (_temp, root) = temp_git_root();
    let path = "nested dir/ñ test.rs";
    fs::create_dir(root.join("nested dir")).unwrap();
    fs::write(root.join(path), "first\nbase\nlast\n").unwrap();
    commit_all(&root, "nested");
    fs::write(root.join(path), "first\nindex\nlast\n").unwrap();
    crate::git::run_git_status_at(&root, ["add", "--", path]).unwrap();
    fs::write(root.join(path), "first\nedited\nlast\n").unwrap();
    for (status, left, right) in [
        (GitFileStatus::Staged, "base", "index"),
        (GitFileStatus::Unstaged, "index", "edited"),
    ] {
        let doc = diff_document(&root, status, path, None);
        assert_side_text(&doc, DiffSideForTest::Left, &["first", left, "last"]);
        assert_side_text(&doc, DiffSideForTest::Right, &["first", right, "last"]);
        assert_eq!(diff_line_totals(&doc), (1, 1));
    }
    let saved = if cfg!(windows) {
        path.replace('/', "\\")
    } else {
        path.into()
    };
    save_workspace_tabs(
        &root,
        vec![workspace_worktree_diff_tab(2, &saved, None, "unstaged")],
        2,
    );
    let mut app = test_app(root.clone());
    finish_diff_loads(&mut app);
    assert!(matches!(&git_diff_tabs(&app)[0].target,GitDiffTarget::Worktree(e) if e.path==path));
    commit_all(&root, "edit nested");
    let sha = crate::git::run_git_at(&root, ["rev-parse", "HEAD"]).unwrap();
    let file = load_git_commit_files(&root, sha.trim(), "edit")
        .unwrap()
        .remove(0);
    let GitDiffContent::Diff(doc) =
        load_git_diff_target_content(&root, &GitDiffTarget::CommitFile(Box::new(file)))
    else {
        panic!()
    };
    assert_side_text(&doc, DiffSideForTest::Left, &["first", "base", "last"]);
    assert_side_text(&doc, DiffSideForTest::Right, &["first", "edited", "last"]);
    assert_eq!(diff_line_totals(&doc), (1, 1));
    let new = "nested dir/renamed.rs";
    crate::git::run_git_status_at(&root, ["mv", path, new]).unwrap();
    fs::write(root.join(new), "first\nlater\nlast\n").unwrap();
    let rename = diff_document(&root, GitFileStatus::Renamed, new, Some(path));
    assert_eq!(diff_line_totals(&rename), (0, 0));
    let edited = diff_document(&root, GitFileStatus::Unstaged, new, Some(path));
    assert_side_text(&edited, DiffSideForTest::Left, &["first", "edited", "last"]);
    assert_eq!(diff_line_totals(&edited), (1, 1));
    fs::remove_file(root.join(new)).unwrap();
    let deleted = diff_document(&root, GitFileStatus::Deleted, new, Some(path));
    assert_eq!(diff_line_totals(&deleted), (0, 3));
    crate::git::run_git_status_at(&root, ["add", "-u"]).unwrap();
    let staged_deletion = diff_document(&root, GitFileStatus::Deleted, path, None);
    assert_side_text(
        &staged_deletion,
        DiffSideForTest::Left,
        &["first", "edited", "last"],
    );
    assert_side_text(&staged_deletion, DiffSideForTest::Right, &[]);
    assert!(
        matches!(load_git_diff_content(&root,&GitChangeEntry::new(GitFileStatus::Unstaged,path)),GitDiffContent::Unsupported(message) if message=="No unstaged changes")
    );
}

#[test]
fn git_diff_external_branch_and_restored_history() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    let sha = app.git_history.commits[0].sha.clone();
    app.git_history_expanded_commit = Some(sha.clone());
    app.refresh_project_state();
    finish_diff_loads(&mut app);
    assert!(!app.git_history_file_cache[&sha].is_empty());
    app.open_git_diff_tab(GitChangeEntry::new(GitFileStatus::Unstaged, "tracked.txt"));
    app.service_diffs();
    crate::git::run_git_status_at(&root, ["switch", "-c", "external"]).unwrap();
    fs::write(root.join("tracked.txt"), "other branch\n").unwrap();
    app.refresh_project_state();
    finish_diff_loads(&mut app);
    let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
        panic!()
    };
    assert_side_text(doc, DiffSideForTest::Right, &["other branch"]);
}

#[test]
fn markdown_ctrl_click_file_restores_source_and_blocks_escape() {
    let (_temp, root) = temp_root();
    let (_other, outside) = temp_root();
    let file = root.join("read.md");
    let target = root.join("next.md");
    let escaped = outside.join("outside.md");
    fs::write(&target, "Intro\n\n## Next section\n\ntext").unwrap();
    fs::write(&escaped, "secret").unwrap();
    fs::write(&file,format!("[local](next.md#next-section) [outside](<{}>) [line](next.md#L3) [bad](next.md#absent)",escaped.as_str().replace('\\',"/"))).unwrap();
    let mut app = test_app(root);
    app.open_file_with_mode(file, TabOpenMode::Preview);
    let id = app.active_tab_id();
    let click = |app: &mut TuiApp, label: &str, mods| {
        let buffer = {
            let _guard = super::super::guarded_fs::forbid_io();
            render_to_buffer(app, 90, 20)
        };
        let (x, y) = text_position(&buffer, label).unwrap();
        let mut event = mouse(MouseEventKind::Down(MouseButton::Left), x, y);
        event.modifiers = mods;
        app.handle_mouse_event(event);
    };
    click(&mut app, "local", KeyModifiers::NONE);
    assert_eq!(app.active_tab_id(), id);
    let (x, y) = text_position(&render_to_buffer(&mut app, 90, 20), "local").unwrap();
    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });
    let buffer = render_to_buffer(&mut app, 90, 20);
    assert!(text_position(&buffer, "local").is_none());
    let mut event = mouse(MouseEventKind::Down(MouseButton::Left), x, y);
    event.modifiers = KeyModifiers::CONTROL;
    app.handle_mouse_event(event);
    assert_eq!(app.active_tab_id(), id);
    assert!(app.command_palette.is_none());
    for label in ["outside", "bad"] {
        click(&mut app, label, KeyModifiers::CONTROL);
        assert_eq!(app.active_tab_id(), id);
        assert!(app.error_message.take().is_some());
    }
    for (label, mode) in [
        ("local", FileViewMode::Preview),
        ("next.md", FileViewMode::Preview),
        ("line", FileViewMode::Source),
    ] {
        click(&mut app, label, KeyModifiers::CONTROL);
        let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
            panic!()
        };
        assert_eq!(tab.link_origin, id, "{:?}", app.error_message);
        assert!(!app.active_pane_tab().unwrap().preview);
        assert!(app.tab_by_id(id.unwrap()).unwrap().preview);
        assert_eq!(tab.view_mode, mode);
        assert_eq!(tab.scroll, 2);
        app.close_active_tab();
        assert_eq!(app.active_tab_id(), id);
    }
    click(&mut app, "local", KeyModifiers::CONTROL);
    let temporary = app.active_tab_id();
    app.open_file_tab(target.clone());
    let persistent = app.active_tab_id();
    assert_ne!(temporary, persistent);
    assert!(matches!(active_tab_kind(&app), Some(MainTabKind::File(f)) if f.link_origin.is_none()));
    app.open_file_tab(target);
    assert_eq!(app.active_tab_id(), persistent);
}

#[test]
fn difficulty_profile_title_menus_and_header_restore_steps_independently() {
    use crate::task_options::RoleSelection;

    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.prompt = "draft stays".to_owned();
    let workflow = app.composer.workflow_id.clone();
    for step in ["implement", "review"] {
        let entries = app.composer_workflow_title_menu_entries_for_step_id(step);
        let labels = entries
            .iter()
            .map(|entry| format!("{entry:?}"))
            .collect::<Vec<_>>();
        assert!(labels[0].contains("View profiles"), "{labels:?}");
        assert!(labels[1].contains("Use manual settings"), "{labels:?}");
        assert!(
            labels.iter().all(|label| !label.contains("Role selection")),
            "{labels:?}"
        );
    }
    let plan_entries = format!(
        "{:?}",
        app.composer_workflow_title_menu_entries_for_step_id("plan")
    );
    assert!(!plan_entries.contains("View profiles"));
    assert!(!plan_entries.contains("Use manual settings"));

    title_menu_action(&mut app, "implement", "Use manual settings");
    assert_eq!(
        app.workflow_node_override(&workflow, "implement")
            .unwrap()
            .role_selection,
        Some(RoleSelection::Manual)
    );
    assert!(app.workflow_node_override(&workflow, "review").is_none());
    let buffer = render_to_buffer(&mut app, 260, 32);
    let text = buffer_to_text(&buffer);
    let header = composer_header_line_text(&mut app, 260, 32);
    assert!(header.contains("Manual [Use profiles]"), "{header}");
    assert_eq!(header.matches("[4 profiles]").count(), 1, "{header}");
    let (manual_x, manual_y) = text_position(&buffer, "Manual").unwrap();
    let manual_cell = &buffer[(manual_x, manual_y)];
    assert_eq!(manual_cell.fg, app.palette.renamed);
    assert_ne!(manual_cell.fg, app.palette.error);
    let (button_x, button_y) = text_position(&buffer, "[Use profiles]").unwrap();
    assert_eq!(buffer[(button_x, button_y)].fg, app.palette.accent);
    assert_eq!(
        profile_header_hit(
            &app,
            "implement",
            ComposerWorkflowProfileAction::RestoreProfiles
        )
        .area
        .width,
        UnicodeWidthStr::width("[Use profiles]") as u16
    );
    assert_eq!(
        profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles)
            .area
            .width,
        UnicodeWidthStr::width("[4 profiles]") as u16
    );
    assert_eq!(manual_y, button_y);
    assert!(
        profile_header_hit(
            &app,
            "implement",
            ComposerWorkflowProfileAction::RestoreProfiles
        )
        .area
        .x > manual_x
    );
    let _ = text;

    app.update_workflow_node_override(&workflow, "implement", |node| {
        node.effort = Some("low".to_owned());
        node.approval_policy = Some(ApprovalPolicy::Auto);
        node.codex_service_tier = Some(CodexServiceTierOverride::Standard);
    });
    let before = app
        .workflow_node_override(&workflow, "implement")
        .unwrap()
        .clone();
    render_to_text(&mut app, 260, 32);
    let review_open =
        profile_header_hit(&app, "review", ComposerWorkflowProfileAction::OpenProfiles);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        review_open.area.x,
        review_open.area.y,
    ));
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowProfiles { ref step_id, .. }) if step_id == "review"
    ));
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.composer.popover.is_none());
    assert!(app.workflow_node_override(&workflow, "review").is_none());
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, "draft stays");

    render_to_text(&mut app, 260, 32);
    let restore = profile_header_hit(
        &app,
        "implement",
        ComposerWorkflowProfileAction::RestoreProfiles,
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        restore.area.x + 1,
        restore.area.y,
    ));
    let after = app
        .workflow_node_override(&workflow, "implement")
        .unwrap()
        .clone();
    assert_eq!(after.role_selection, Some(RoleSelection::ByDifficulty));
    assert_eq!(after.harness, before.harness);
    assert_eq!(after.model, before.model);
    assert_eq!(after.effort, before.effort);
    assert_eq!(after.approval_policy, before.approval_policy);
    assert_eq!(after.codex_service_tier, before.codex_service_tier);
    let header = composer_header_line_text(&mut app, 260, 32);
    assert!(!header.contains("Manual"), "{header}");
    assert_eq!(header.matches("[4 profiles]").count(), 2, "{header}");

    title_menu_action(&mut app, "implement", "Use manual settings");
    title_menu_action(&mut app, "review", "Use manual settings");
    let header = composer_header_line_text(&mut app, 260, 32);
    assert_eq!(
        header.matches("Manual [Use profiles]").count(),
        2,
        "{header}"
    );
    let review_restore = profile_header_hit(
        &app,
        "review",
        ComposerWorkflowProfileAction::RestoreProfiles,
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        review_restore.area.x,
        review_restore.area.y,
    ));
    assert_eq!(
        app.workflow_node_override(&workflow, "review")
            .unwrap()
            .role_selection,
        Some(RoleSelection::ByDifficulty)
    );
    assert_eq!(
        app.workflow_node_override(&workflow, "implement")
            .unwrap()
            .role_selection,
        Some(RoleSelection::Manual)
    );
    let header = composer_header_line_text(&mut app, 260, 32);
    assert!(header.contains("Manual [Use profiles]"), "{header}");
    assert_eq!(header.matches("[4 profiles]").count(), 1, "{header}");

    title_menu_action(&mut app, "review", "Use manual settings");
    title_menu_action(&mut app, "implement", "Use profiles");
    assert_eq!(
        app.workflow_node_override(&workflow, "implement")
            .unwrap()
            .role_selection,
        Some(RoleSelection::ByDifficulty)
    );
    assert_eq!(
        app.workflow_node_override(&workflow, "review")
            .unwrap()
            .role_selection,
        Some(RoleSelection::Manual)
    );
    let restored = app.effective_workflow_step_profile(
        &workflow,
        app.workflow_graph_for_id(&workflow)
            .unwrap()
            .step("implement")
            .unwrap(),
    );
    assert_eq!(restored.effort.as_deref(), Some("low"));
    assert_eq!(app.composer.prompt, "draft stays");
}

#[test]
fn opencode_chat_failed_redraw_disables_consent() -> anyhow::Result<()> {
    use super::super::terminal::draw_console_frame;
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_chat_draft(InteractiveHarness::OpenCode, InteractivePreset::Default, 0);
    app.composer.set_prompt("keep".into());
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_key(key(KeyCode::Enter), &tx, &logs)?;
    let mut terminal = Terminal::new(RecordingBackend::new(120, 36))?;
    let viewport = || Ok(Rect::new(0, 0, 120, 36));
    draw_console_frame(&mut terminal, &mut app, false, viewport)?;
    app.handle_key(key(KeyCode::Down), &tx, &logs)?;
    terminal.backend_mut().fail_next = Some(RecordingBackendCall::Flush);
    assert!(draw_console_frame(&mut terminal, &mut app, false, viewport).is_err());
    app.handle_key(key(KeyCode::Enter), &tx, &logs)?;
    assert!(app.opencode_view.is_some());
    assert!(!crate::opencode_trust::repo_is_trusted(&root));
    draw_console_frame(&mut terminal, &mut app, true, viewport)?;
    app.handle_key(key(KeyCode::Enter), &tx, &logs)?;
    assert!(app.opencode_view.is_none());
    assert_eq!(app.composer.prompt, "keep");
    Ok(())
}

#[test]
fn muse_consent_workspace_chat_mouse_cancel_and_stale_replacement() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut tab = codex_session_stub("Muse");
    tab.harness = InteractiveHarness::Muse;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    let ask = |app: &mut TuiApp| {
        let (answer_sender, rx) = mpsc::unbounded_channel();
        let mut question = "Muse repository permission\nWritable chat".to_string();
        let token = crate::acp::tag_question_request(&mut question);
        app.handle_codex_session_event(
            tab_id,
            CodexSessionEvent::UserQuestion {
                question,
                answer_sender,
                explain: None,
                kind: HarnessQuestionKind::MuseConsent,
                restored_indices: vec![1],
                options: ["Grant permission", "Cancel"]
                    .map(|label| UserQuestionOption {
                        label: label.into(),
                        ..Default::default()
                    })
                    .to_vec(),
            },
        );
        (token, rx)
    };
    let (_, mut first) = ask(&mut app);
    render_to_text(&mut app, 100, 24);
    let cancel = app.layout.user_question_option_hits[1].area;
    let (token, mut current) = ask(&mut app);
    let click = |app: &mut TuiApp| {
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), cancel.x, cancel.y),
            &app_tx,
            &log_tx,
        )
        .unwrap()
    };
    click(&mut app);
    assert!(first.try_recv().is_err() && current.try_recv().is_err());
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_text(&mut app, 100, 24);
    let mut release = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE);
    release.kind = crossterm::event::KeyEventKind::Release;
    app.handle_key(release, &app_tx, &log_tx).unwrap();
    assert!(current.try_recv().is_err());
    click(&mut app);
    let answer = current.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["acpRequest"], token);
    assert!(app.pending_user_question_dialog().is_none());
}
