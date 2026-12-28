use super::*;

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
fn terminal_title_tracks_cold_warm_and_refreshed_dashboard_draws() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (app_tx, _log_tx) = test_channels();
    app.open_core_tab(MainView::Dashboard);
    app.focus_pane = FocusPane::Composer;
    app.runtime_tx = Some(app_tx);

    let mut parent = dashboard_recent_task(&root, "parent", TaskStatus::Running);
    parent.metadata.kind = TaskKind::SubtaskGroup {
        title: "parent".to_owned(),
    };
    let active_snapshot = TaskDashboardSnapshot {
        tasks: vec![
            dashboard_recent_task(&root, "running-one", TaskStatus::Running),
            dashboard_recent_task(&root, "running-two", TaskStatus::Running),
            dashboard_recent_task(&root, "queued-one", TaskStatus::Queued),
            dashboard_recent_task(&root, "queued-two", TaskStatus::Queued),
            dashboard_recent_task(&root, "waiting", TaskStatus::WaitingForDependencies),
            dashboard_recent_task(&root, "completed", TaskStatus::Completed),
            parent,
        ],
        ..TaskDashboardSnapshot::default()
    };

    let mut emitter = TerminalTitleEmitter::default();
    let mut written = Vec::new();
    let mut draw_and_check = |app: &mut TuiApp, expected: &[&str]| {
        let _ = render_to_buffer(app, 120, 32);
        emitter
            .sync(app.terminal_title_counts, |title| {
                written.push(title.to_owned());
                Ok(())
            })
            .unwrap();
        assert_eq!(written, expected);
    };

    reset_projection_load_counts();
    let _guard = super::super::guarded_fs::forbid_io();
    draw_and_check(&mut app, &["Forgra"]);
    draw_and_check(&mut app, &["Forgra"]);

    let active = "Forgra \u{2014} 2 running, 3 queued";
    let active_counts = TerminalTitleCounts {
        running: 2,
        queued: 3,
    };
    for (stale, result) in [
        (false, Ok(Box::new(active_snapshot))),
        (true, Ok(Box::default())),
        (false, Err("simulated refresh failure".to_owned())),
    ] {
        let generation = app.task_dashboard_projection.begin_refresh().unwrap();
        if stale {
            app.invalidate_task_dashboard_projection(None);
        }
        app.handle_projection_message(
            TuiProjectionMessage::TaskDashboard { generation, result },
            None,
        );
        assert_eq!(app.terminal_title_counts, active_counts);
        draw_and_check(&mut app, &["Forgra", active]);
        draw_and_check(&mut app, &["Forgra", active]);
    }

    let generation = app.task_dashboard_projection.begin_refresh().unwrap();
    app.handle_projection_message(
        TuiProjectionMessage::TaskDashboard {
            generation,
            result: Ok(Box::default()),
        },
        None,
    );
    assert_eq!(app.terminal_title_counts, TerminalTitleCounts::default());
    draw_and_check(&mut app, &["Forgra", active, "Forgra"]);
    assert_eq!(projection_load_count(), 0);
    assert_eq!(dashboard_audit_load_count(), 0);
}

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
fn acp_stop_confirmation_renders_on_chat_tab_without_dashboard_and_over_pending_question() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut tab = codex_session_stub("Antigravity chat");
    tab.harness = InteractiveHarness::Antigravity;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Antigravity requests permission\n{}".to_owned(),
            options: vec![UserQuestionOption {
                label: "Allow once".to_owned(),
                description: "allow".to_owned(),
                recommended: false,
            }],
            kind: HarnessQuestionKind::AcpPermission,
            answer_sender: answer_tx,
        },
    );
    let _ = render_to_text(&mut app, 100, 26);
    assert!(!app.dashboard_visible_in_any_pane());
    assert!(app.protected_user_question_key.is_some());

    assert!(app.confirm_acp_stop(tab_id));
    let text = render_to_text(&mut app, 100, 26);
    assert!(
        text.contains("Stop this Antigravity turn") && text.contains("[ Confirm ]"),
        "{text}"
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        codex_session_tab_ref(&app, tab_id)
            .cancellation_token
            .is_cancelled()
    );
    app.handle_codex_session_event(tab_id, CodexSessionEvent::Stopped);
    assert!(!codex_session_tab_ref(&app, tab_id).status.is_running());
}

#[test]
fn dashboard_progress_follows_displayed_child_without_countdown() {
    use crate::harness_adapters::HarnessStreamEvent;
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Running,
    );
    let running = super::super::scheduler::ActiveTaskPhase::Running;
    let first_key = insert_scheduler_task(&mut app, &first, running);
    let second_key = insert_scheduler_task(&mut app, &second, running);
    app.recent_tasks = vec![parent, first, second];
    app.open_or_focus_active_task_output(second_key);
    app.close_active_tab();
    assert!(app.active_tasks[&second_key].detached);
    // Leave enough spare width on the card for optional readings.
    for child in &mut app.recent_tasks[1..] {
        child.metadata.labels = vec![
            "implementation".into(),
            "verification".into(),
            "review".into(),
        ];
    }
    for (task_key, step, used) in [(first_key, "done", 42), (second_key, "current", 63)] {
        app.handle_task_event(
            task_key,
            TaskEvent::Harness(HarnessStreamEvent::Progress {
                step_id: step.into(),
                update: crate::agent_progress::Update::Context(Some(
                    crate::agent_progress::Context {
                        used,
                        capacity: Some(100),
                    },
                )),
            }),
        );
    }
    let text = render_to_text(&mut app, 180, 40);
    assert!(!text.contains("ETA "));
    assert!(text.contains(" ctx 42% ┘"), "{text}");
    assert_eq!(text.matches("ctx ").count(), 1, "{text}");
    assert!(!text.contains("ctx 63%"));
    app.active_tasks.remove(&first_key);
    app.recent_tasks[1].metadata.status = TaskStatus::Completed;
    let text = render_to_text(&mut app, 180, 40);
    assert!(!text.contains("ETA "));
    assert!(text.contains(" ctx 63% ┘"), "{text}");
    let active = app.active_tasks.get_mut(&second_key).unwrap();
    active.progress.entries.push(crate::agent_progress::Entry {
        text: "Checking".into(),
        status: crate::agent_progress::Status::Active,
    });
    assert!(render_to_text(&mut app, 180, 40).contains("└ 0/1"));
    app.active_tasks
        .get_mut(&second_key)
        .unwrap()
        .queued_live_questions
        .push_back(super::super::active_task::LiveUserQuestion {
            explain: None,
            step_id: "current".into(),
            question: "Continue?".into(),
            options: Vec::new(),
            kind: HarnessQuestionKind::Clarification,
            restored_indices: Vec::new(),
        });
    for _ in 0..2 {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 180, 40);
        assert!(text.contains(" ctx 63% ┘"), "{text}");
        assert!(!text.contains("└ 0/1"), "{text}");
    }
    app.active_tasks
        .get_mut(&second_key)
        .unwrap()
        .queued_live_questions
        .clear();
    app.recent_tasks[2].metadata.status = TaskStatus::WaitingForUser;
    for _ in 0..2 {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 180, 40);
        assert!(text.contains(" ctx 63% ┘"), "{text}");
        assert!(!text.contains("└ 0/1"), "{text}");
        assert_eq!(text.matches("ctx ").count(), 1, "{text}");
    }
    app.abort_all_active_tasks();
}

#[test]
fn dashboard_rate_limit_uses_only_the_displayed_child_and_its_own_clock() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Running,
        TaskStatus::Running,
    );
    let running = super::super::scheduler::ActiveTaskPhase::Running;
    let first_key = insert_scheduler_task(&mut app, &first, running);
    let second_key = insert_scheduler_task(&mut app, &second, running);
    app.recent_tasks = vec![parent, first, second];
    let start = Instant::now();
    send_rate_limit(&mut app, second_key, "current", Some(start));
    let hidden = render_to_text(&mut app, 180, 40);
    assert!(!hidden.contains("Rate limited"), "{hidden}");
    send_rate_limit(
        &mut app,
        first_key,
        "done",
        Some(start - Duration::from_secs(64)),
    );
    let visible = render_to_text(&mut app, 180, 40);
    assert!(visible.contains("Rate limited · 1m04s"), "{visible}");
    assert_eq!(visible.matches("Rate limited").count(), 1);
    send_rate_limit(&mut app, first_key, "done", None);
    assert!(!render_to_text(&mut app, 180, 40).contains("Rate limited"));
    assert_eq!(
        app.active_tasks[&second_key].rate_limit_started_at,
        Some(start)
    );
    app.active_tasks.remove(&first_key);
    app.recent_tasks[1].metadata.status = TaskStatus::Completed;
    let switched = render_to_text(&mut app, 180, 40);
    assert!(switched.contains("Rate limited · 0s"), "{switched}");
}

#[test]
fn dashboard_running_chat_progress_stays_on_border_and_out_of_copied_text() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let title = "Review changes";
    let record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        title.into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    let mut chat = codex_session_stub(title);
    chat.session_id = record.id;
    app.interactive_sessions = vec![record];
    app.open_core_tab(MainView::Dashboard);
    let scope = TaskDetailHitScope::Dashboard;
    let area = |app: &TuiApp| {
        main_hit_with_scope(app, scope, |kind| {
            matches!(kind, MainContentHitKind::DashboardCard(_))
        })
        .area
    };
    render_to_text(&mut app, 140, 30);
    let before = area(&app);
    chat.progress.context = Some(Context {
        used: 42_000,
        capacity: None,
    });
    chat.progress.entries.push(Entry {
        text: "Read changes".into(),
        status: Status::Completed,
    });
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.open_core_tab(MainView::Dashboard);
    let buffer = render_to_buffer(&mut app, 140, 30);
    let card = area(&app);
    assert_eq!(card, before);
    let border = buffer_row_text(&buffer, card.bottom() - 1, card.x, card.width);
    assert!(border.starts_with('└'), "{border}");
    assert!(border.starts_with("└ 1/1"), "{border}");
    assert!(border.ends_with(" ctx 42k ┘"), "{border}");
    let text = buffer_to_text(&buffer);
    assert_eq!(text.matches("ctx ").count(), 1);
    assert_eq!(text.matches("└ 1/1").count(), 1);

    take_test_clipboard_text();
    app.select_all_dashboard_card_text_for_scope(scope);
    app.copy_dashboard_card_text_selection_for_scope(scope);
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.contains(title));
    assert!(!copied.contains("ctx") && !copied.contains("List"));
}

fn checklist_hit_text(buffer: &Buffer, hit: &DashboardChecklistHit) -> String {
    (0..hit.area.width)
        .map(|dx| buffer[(hit.area.x + dx, hit.area.y)].symbol().to_string())
        .collect()
}

fn assert_checklist_hit_cells(
    app: &TuiApp,
    buffer: &Buffer,
    hit: &DashboardChecklistHit,
    expected: &str,
) {
    assert_eq!(checklist_hit_text(buffer, hit), expected);
    let fg = app.palette.muted_style().fg;
    for dx in 0..hit.area.width {
        let cell = &buffer[(hit.area.x + dx, hit.area.y)];
        assert!(cell.modifier.contains(Modifier::UNDERLINED), "cell {dx}");
        assert_eq!(Some(cell.fg), fg, "cell {dx}");
    }
    // First and last clickable cells resolve; padding, separators, adjacent
    // readings and border neighbours do not.
    assert_eq!(
        app.dashboard_checklist_hit_at(hit.area.x, hit.area.y),
        Some(*hit)
    );
    assert_eq!(
        app.dashboard_checklist_hit_at(hit.area.right() - 1, hit.area.y),
        Some(*hit)
    );
    assert_eq!(
        app.dashboard_checklist_hit_at(hit.area.x - 1, hit.area.y),
        None
    );
    assert_eq!(
        app.dashboard_checklist_hit_at(hit.area.right(), hit.area.y),
        None
    );
    assert_eq!(
        app.dashboard_checklist_hit_at(hit.area.x, hit.area.y - 1),
        None
    );
    assert_eq!(
        app.dashboard_checklist_hit_at(hit.area.x, hit.area.y + 1),
        None
    );
}

#[test]
fn dashboard_checklist_hit_tracks_active_workflow_progress() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let mut run = dashboard_recent_task(&root, "checklist-target", TaskStatus::Running);
    // Leave enough spare width on the card for every optional reading.
    run.metadata.labels = vec![
        "implementation".into(),
        "verification".into(),
        "review".into(),
    ];
    let run_id = run.metadata.id;
    let key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.recent_tasks = vec![run];
    {
        let active = app.active_tasks.get_mut(&key).unwrap();
        active.progress.context = Some(Context {
            used: 42,
            capacity: Some(100),
        });
        active.progress.entries = vec![
            Entry {
                text: "first".into(),
                status: Status::Completed,
            },
            Entry {
                text: "second".into(),
                status: Status::Completed,
            },
            Entry {
                text: "third".into(),
                status: Status::Active,
            },
            Entry {
                text: "fourth".into(),
                status: Status::Pending,
            },
        ];
        active.progress.apply(
            crate::agent_progress::acp_tool(
                "call",
                &serde_json::json!({"title": "launch_subagent"}),
                false,
            )
            .unwrap(),
        );
    }
    app.open_core_tab(MainView::Dashboard);
    let guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 168, 40);
    let hits = app.layout.dashboard_checklist_hits.clone();
    assert_eq!(hits.len(), 1, "{}", buffer_to_text(&buffer));
    let hit = hits[0];
    assert_eq!(hit.selection, TaskCardSelection::Active(key));
    assert_eq!(hit.task_id, Some(run_id));
    assert_eq!(hit.source, DashboardProgressSource::ActiveTask(key));
    let card_hit = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Active(k)) if *k == key),
    );
    assert_eq!(hit.pane_id, card_hit.pane_id);
    assert_eq!(hit.tab_id, card_hit.tab_id);
    // The checklist rectangle sits strictly inside the unchanged card hit,
    // on its bottom border row.
    assert!(card_hit.area.x < hit.area.x && hit.area.right() < card_hit.area.right());
    assert_eq!(hit.area.y, card_hit.area.bottom() - 1);
    assert_eq!(hit.card_area, card_hit.area);
    assert_checklist_hit_cells(&app, &buffer, &hit, "2/4");
    let progress = app
        .dashboard_checklist_progress_for_hit(&hit)
        .expect("active checklist resolves");
    assert_eq!(progress.count_label(), Some("2/4".to_owned()));
    assert_eq!(progress.entries.len(), 4);
    assert_eq!(progress.agents.len(), 1);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("└ 2/4"), "{text}");
    assert!(text.contains("Agents 1 · ctx 42%"), "{text}");
    assert!(!text.contains("List "), "{text}");
    // Warm rendering under the no-I/O guard rebuilds the identical target.
    let warm = render_to_buffer(&mut app, 168, 40);
    assert_eq!(warm, buffer);
    assert_eq!(app.layout.dashboard_checklist_hits, hits);
    drop(guard);

    // A waiting task suppresses the label and its target together.
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .queued_live_questions
        .push_back(super::super::active_task::LiveUserQuestion {
            explain: None,
            step_id: "step".into(),
            question: "Continue?".into(),
            options: Vec::new(),
            kind: HarnessQuestionKind::Clarification,
            restored_indices: Vec::new(),
        });
    let buffer = render_to_buffer(&mut app, 168, 40);
    assert!(app.layout.dashboard_checklist_hits.is_empty());
    assert!(!buffer_to_text(&buffer).contains("└ 2/4"));
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .queued_live_questions
        .clear();

    // Clearing the checklist removes the target on the next frame.
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .progress
        .entries
        .clear();
    let _ = render_to_buffer(&mut app, 168, 40);
    assert!(app.layout.dashboard_checklist_hits.is_empty());

    // Resolution always reads current in-memory progress and rejects
    // mismatched or disappeared sources instead of the captured frame.
    app.active_tasks.get_mut(&key).unwrap().progress.entries = vec![Entry {
        text: "only".into(),
        status: Status::Completed,
    }];
    let resolved = app
        .dashboard_checklist_progress_for_hit(&hit)
        .expect("same source still resolves");
    assert_eq!(resolved.count_label(), Some("1/1".to_owned()));
    let mut mismatched_task = hit;
    mismatched_task.task_id = Some(uuid::Uuid::new_v4());
    assert!(
        app.dashboard_checklist_progress_for_hit(&mismatched_task)
            .is_none()
    );
    let mut mismatched_source = hit;
    mismatched_source.source = DashboardProgressSource::ActiveTask(key + 999);
    assert!(
        app.dashboard_checklist_progress_for_hit(&mismatched_source)
            .is_none()
    );
    app.active_tasks.remove(&key);
    assert!(app.dashboard_checklist_progress_for_hit(&hit).is_none());
}

#[test]
fn dashboard_checklist_hit_follows_displayed_grouped_child() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (parent, first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    second.metadata.labels = vec![
        "implementation".into(),
        "verification".into(),
        "review".into(),
    ];
    let parent_id = parent.metadata.id;
    let second_id = second.metadata.id;
    let key = insert_scheduler_task(
        &mut app,
        &second,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.recent_tasks = vec![parent, first, second];
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.progress.context = Some(Context {
        used: 63,
        capacity: Some(100),
    });
    active.progress.entries = vec![
        Entry {
            text: "second-child-done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "second-child-current".into(),
            status: Status::Active,
        },
    ];
    app.open_core_tab(MainView::Dashboard);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 180, 40);
    let hits = &app.layout.dashboard_checklist_hits;
    assert_eq!(hits.len(), 1, "{}", buffer_to_text(&buffer));
    let hit = hits[0];
    assert_eq!(hit.selection, TaskCardSelection::Recent(parent_id));
    assert_eq!(hit.task_id, Some(second_id));
    assert_eq!(hit.source, DashboardProgressSource::ActiveTask(key));
    assert_checklist_hit_cells(&app, &buffer, &hit, "1/2");
    let progress = app
        .dashboard_checklist_progress_for_hit(&hit)
        .expect("displayed child resolves");
    assert_eq!(progress.entries[0].text, "second-child-done");
    assert_eq!(buffer_to_text(&buffer).matches("└ 1/2").count(), 1);
}

#[test]
fn dashboard_checklist_hit_tracks_standalone_chat() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let title = "Review changes";
    let record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        title.into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    let record_id = record.id;
    let mut chat = codex_session_stub(title);
    chat.session_id = record_id;
    chat.progress.context = Some(Context {
        used: 42_000,
        capacity: None,
    });
    chat.progress.entries = vec![
        Entry {
            text: "Read changes".into(),
            status: Status::Completed,
        },
        Entry {
            text: "Review changes".into(),
            status: Status::Active,
        },
    ];
    app.interactive_sessions = vec![record];
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.open_core_tab(MainView::Dashboard);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 30);
    let hits = &app.layout.dashboard_checklist_hits;
    assert_eq!(hits.len(), 1, "{}", buffer_to_text(&buffer));
    let hit = hits[0];
    assert_eq!(hit.selection, TaskCardSelection::Session(record_id));
    assert_eq!(hit.task_id, Some(record_id));
    assert_eq!(hit.source, DashboardProgressSource::ChatSession(record_id));
    assert_checklist_hit_cells(&app, &buffer, &hit, "1/2");
    assert_eq!(hit.area.x, hit.card_area.x + 2);
    let border = buffer_row_text(&buffer, hit.area.y, hit.card_area.x, hit.card_area.width);
    assert!(border.starts_with("└ 1/2"), "{border}");
    let progress = app
        .dashboard_checklist_progress_for_hit(&hit)
        .expect("chat checklist resolves");
    assert_eq!(progress.entries.len(), 2);
    assert_eq!(progress.entries[1].text, "Review changes");
    let mut mismatched_source = hit;
    mismatched_source.source = DashboardProgressSource::ChatSession(uuid::Uuid::new_v4());
    assert!(
        app.dashboard_checklist_progress_for_hit(&mismatched_source)
            .is_none()
    );
    let mut mismatched_task = hit;
    mismatched_task.task_id = Some(uuid::Uuid::new_v4());
    assert!(
        app.dashboard_checklist_progress_for_hit(&mismatched_task)
            .is_none()
    );

    // The tab may still have progress after its Dashboard record disappears.
    app.interactive_sessions.clear();
    assert!(app.dashboard_checklist_progress_for_hit(&hit).is_none());
    app.selected_task_card = None;
    click_dashboard_checklist(&mut app, hit);
    assert!(app.dashboard_checklist_dialog.is_none());
    assert!(app.mouse.pending_dashboard_card_click.is_none());
    assert!(app.selected_task_card.is_none());
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(app.selected_task_card.is_none());
}

#[test]
fn dashboard_checklist_hit_tracks_ask_continuation() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let mut metadata = TaskMetadata::new(
        "ask",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "Original".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "ask".into(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/01-ask.md".into()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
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
    let run_id = metadata.id;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: task_root(&root, run_id),
    }];
    let record = dashboard_ask_conversation(
        &root,
        run_id,
        InteractiveSessionStatus::Running,
        OffsetDateTime::now_utc(),
    );
    let chat_id = record.id;
    let mut chat = codex_session_stub("Follow-up");
    chat.session_id = chat_id;
    chat.ask = Some(super::super::ask_chat::AskKey {
        task: run_id,
        sequence: 1,
    });
    chat.progress.context = Some(Context {
        used: 10,
        capacity: Some(100),
    });
    chat.progress.entries = vec![
        Entry {
            text: "ask-done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "ask-current".into(),
            status: Status::Active,
        },
    ];
    app.interactive_sessions = vec![record];
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.open_core_tab(MainView::Dashboard);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 160, 40);
    let hits = &app.layout.dashboard_checklist_hits;
    assert_eq!(hits.len(), 1, "{}", buffer_to_text(&buffer));
    let hit = hits[0];
    assert_eq!(hit.selection, TaskCardSelection::Recent(run_id));
    assert_eq!(hit.task_id, Some(run_id));
    assert_eq!(hit.source, DashboardProgressSource::ChatSession(chat_id));
    assert_checklist_hit_cells(&app, &buffer, &hit, "1/2");
    let progress = app
        .dashboard_checklist_progress_for_hit(&hit)
        .expect("ask checklist resolves");
    assert_eq!(progress.entries[0].text, "ask-done");
    let mut mismatched_task = hit;
    mismatched_task.task_id = Some(uuid::Uuid::new_v4());
    assert!(
        app.dashboard_checklist_progress_for_hit(&mismatched_task)
            .is_none()
    );
    let mut mismatched_source = hit;
    mismatched_source.source = DashboardProgressSource::ChatSession(uuid::Uuid::new_v4());
    assert!(
        app.dashboard_checklist_progress_for_hit(&mismatched_source)
            .is_none()
    );
}

#[test]
fn dashboard_checklist_hit_rebuilds_at_every_width() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let run = dashboard_recent_task(&root, "checklist-resize", TaskStatus::Running);
    let key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.recent_tasks = vec![run];
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.progress.context = Some(Context {
        used: 42,
        capacity: Some(100),
    });
    active.progress.entries = (0..12)
        .map(|index| Entry {
            text: format!("step {index}"),
            status: if index < 5 {
                Status::Completed
            } else if index == 5 {
                Status::Active
            } else {
                Status::Pending
            },
        })
        .collect();
    app.open_core_tab(MainView::Dashboard);
    let mut widest_area = None;
    for width in [36u16, 44, 52, 64, 80, 96, 120, 160, 200] {
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, width, 40);
        drop(_guard);
        let hits = &app.layout.dashboard_checklist_hits;
        assert!(hits.len() <= 1, "width {width}");
        // No difficulty badge is present, so every underlined breakdown cell
        // in the frame must be covered by the checklist hit.
        let mut underlined = Vec::new();
        for y in 0..40 {
            for x in 0..width {
                if buffer[(x, y)].modifier.contains(Modifier::UNDERLINED) {
                    underlined.push((x, y));
                }
            }
        }
        let mut hit_cells: Vec<(u16, u16)> = hits
            .iter()
            .flat_map(|hit| (0..hit.area.width).map(move |dx| (hit.area.x + dx, hit.area.y)))
            .collect();
        underlined.sort_unstable();
        hit_cells.sort_unstable();
        assert_eq!(underlined, hit_cells, "width {width}");
        if let Some(hit) = hits.first() {
            assert_checklist_hit_cells(&app, &buffer, hit, "5/12");
            if width == 200 {
                widest_area = Some(hit.area);
            }
        }
    }
    let widest_area = widest_area.expect("checklist visible at widest width");
    let _ = render_to_buffer(&mut app, 200, 40);
    assert_eq!(app.layout.dashboard_checklist_hits[0].area, widest_area);
}

#[test]
fn dashboard_checklist_hits_stay_out_of_archived_tasks() {
    use crate::agent_progress::{Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.dashboard_max_age_hours = 1;
    app.dashboard_max_age_hours_config = Some(1);
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Old chat".into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    record.mark_terminal(InteractiveSessionStatus::Completed);
    let old = OffsetDateTime::now_utc() - time::Duration::hours(2);
    record.updated_at = old;
    record.completed_at = Some(old);
    let mut chat = codex_session_stub("Old chat");
    chat.session_id = record.id;
    chat.progress.entries = vec![Entry {
        text: "done".into(),
        status: Status::Completed,
    }];
    app.interactive_sessions = vec![record];
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.open_core_tab(MainView::ArchivedTasks);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Old chat"), "{text}");
    assert!(!text.contains("List "), "{text}");
    assert!(app.layout.dashboard_checklist_hits.is_empty());
}

fn dashboard_checklist_workflow_app(
    root: &Utf8Path,
    entries: Vec<crate::agent_progress::Entry>,
    context: Option<crate::agent_progress::Context>,
) -> (TuiApp, TaskKey, uuid::Uuid) {
    let mut app = test_app(root.to_path_buf());
    app.set_side_panel_visible(false);
    let mut run = dashboard_recent_task(root, "checklist-dialog", TaskStatus::Running);
    run.metadata.labels = vec![
        "implementation".into(),
        "verification".into(),
        "review".into(),
    ];
    let run_id = run.metadata.id;
    let key = insert_scheduler_task(
        &mut app,
        &run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.recent_tasks = vec![run];
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.progress.context = context;
    active.progress.entries = entries;
    app.open_core_tab(MainView::Dashboard);
    (app, key, run_id)
}

fn click_dashboard_checklist(app: &mut TuiApp, hit: DashboardChecklistHit) {
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
}

#[test]
fn dashboard_checklist_dialog_opens_for_workflow_card_and_scrolls() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = (0..12)
        .map(|i| Entry {
            text: format!("step {i}"),
            status: if i < 5 {
                Status::Completed
            } else if i == 5 {
                Status::Active
            } else {
                Status::Pending
            },
        })
        .collect();
    let (mut app, key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    app.active_tasks.get_mut(&key).unwrap().progress.apply(
        crate::agent_progress::acp_tool(
            "call",
            &serde_json::json!({"title": "launch_subagent"}),
            false,
        )
        .unwrap(),
    );
    let (app_tx, log_tx) = test_channels();
    let guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 168, 40);
    let hits = app.layout.dashboard_checklist_hits.clone();
    assert_eq!(hits.len(), 1);
    let hit = hits[0];

    // The cell beside the checklist reading keeps its ordinary card click.
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x - 1,
        hit.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        hit.area.x - 1,
        hit.area.y,
    ));
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Active(key)));
    app.selected_task_card = None;

    let pane_before = app.active_pane_id;
    let tab_before = app.active_pane_tab_id();
    let focus_before = app.focus_pane;
    click_dashboard_checklist(&mut app, hit);
    let dialog = app
        .dashboard_checklist_dialog
        .as_ref()
        .expect("checklist dialog opens");
    assert_eq!(dialog.target, hit);
    assert_eq!(dialog.scroll.offset, 0);
    assert!(dialog.rendered.is_none());
    assert_eq!(app.selected_task_card, None);
    assert_eq!(app.active_pane_id, pane_before);
    assert_eq!(app.active_pane_tab_id(), tab_before);
    assert_eq!(app.focus_pane, focus_before);
    assert!(app.progress_dialog.is_none());

    let text = render_to_text(&mut app, 168, 40);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("42 / 100 tokens"), "{text}");
    assert!(text.contains("Checklist   5/12"), "{text}");
    assert!(text.contains("step 5"), "{text}");
    assert!(text.contains("Subagents"), "{text}");
    assert!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .rendered
            .is_some()
    );

    for (code, expected) in [
        (KeyCode::Down, 1),
        (KeyCode::PageDown, 11),
        (KeyCode::Up, 10),
        (KeyCode::PageUp, 0),
    ] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
        assert_eq!(
            app.dashboard_checklist_dialog
                .as_ref()
                .unwrap()
                .scroll
                .offset,
            expected,
            "{code:?}"
        );
    }
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 5, 5));
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        1
    );
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, 5, 5));
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        0
    );
    for kind in [KeyEventKind::Release, KeyEventKind::Repeat] {
        let mut event = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        event.kind = kind;
        handle_terminal_event(&mut app, &app_tx, &log_tx, Event::Key(event)).unwrap();
        assert_eq!(
            app.dashboard_checklist_dialog
                .as_ref()
                .unwrap()
                .scroll
                .offset,
            0,
            "{kind:?}"
        );
    }
    app.handle_key(
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 168, 40);
    assert!(text.contains("step 11"), "{text}");
    let offset = app
        .dashboard_checklist_dialog
        .as_ref()
        .unwrap()
        .scroll
        .offset;
    assert!(offset <= 12, "offset {offset}");
    app.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        0
    );

    // Ordinary typing, quit and paste never reach the surface beneath.
    app.handle_key(
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(app.dashboard_checklist_dialog.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_paste("hello").unwrap();
    assert!(app.composer.prompt.is_empty());
    assert!(app.dashboard_checklist_dialog.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dashboard_checklist_dialog.is_none());
    let text = render_to_text(&mut app, 168, 40);
    assert!(!text.contains("Agent Progress"), "{text}");

    // A higher-priority confirmation preempts the dialog and its keys.
    click_dashboard_checklist(&mut app, hit);
    assert!(app.dashboard_checklist_dialog.is_some());
    let _ = render_to_buffer(&mut app, 168, 40);
    app.confirmation = Some(("Quit?".into(), ConfirmAction::QuitAfterAbortAllTasks));
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dashboard_checklist_dialog.is_none());
    assert!(app.confirmation.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(app.dashboard_checklist_dialog.is_none());
    drop(guard);
}

#[test]
fn dashboard_checklist_dialog_anchors_to_card_with_connector_and_fallback() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = vec![
        Entry {
            text: "first done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "second active".into(),
            status: Status::Active,
        },
        Entry {
            text: "third pending".into(),
            status: Status::Pending,
        },
    ];
    let (mut app, _key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 168, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    click_dashboard_checklist(&mut app, hit);
    let buffer = render_to_buffer(&mut app, 168, 40);
    let dialog = app.dashboard_checklist_dialog.as_ref().unwrap();
    let rendered = dialog.rendered.expect("anchored popup");
    let card = dialog.target.card_area;
    assert_eq!(card, hit.card_area);
    assert!(!buffer_to_text(&buffer).contains("List "), "no List prefix");

    // Stacked placement wins: exactly a two-cell gap above or below.
    let below = rendered.y == card.bottom() + 2;
    let above = card.y == rendered.bottom() + 2;
    assert!(below ^ above, "rendered {rendered:?} card {card:?}");
    let (arrow_y, line_y, arrow, line) = if below {
        (card.bottom(), card.bottom() + 1, "↑", "│")
    } else {
        (rendered.bottom() + 1, rendered.bottom(), "↓", "│")
    };
    let arrow_x = (rendered.x..rendered.right())
        .find(|x| buffer[(*x, arrow_y)].symbol() == arrow)
        .expect("ownership arrow in the gap");
    assert_eq!(buffer[(arrow_x, line_y)].symbol(), line);
    assert_eq!(buffer[(arrow_x, arrow_y)].fg, buffer[(card.x, card.y)].fg);
    assert!(buffer[(arrow_x, arrow_y)].modifier.contains(Modifier::BOLD));

    // ASCII mode uses the same connector with ASCII glyphs.
    app.icon_mode = IconMode::Ascii;
    let buffer = render_to_buffer(&mut app, 168, 40);
    let dialog = app.dashboard_checklist_dialog.as_ref().unwrap();
    let rendered = dialog.rendered.unwrap();
    let card = dialog.target.card_area;
    let below = rendered.y == card.bottom() + 2;
    let (arrow_y, line_y, arrow) = if below {
        (card.bottom(), card.bottom() + 1, "^")
    } else {
        (rendered.bottom() + 1, rendered.bottom(), "v")
    };
    let arrow_x = (rendered.x..rendered.right())
        .find(|x| buffer[(*x, arrow_y)].symbol() == arrow)
        .expect("ascii ownership arrow in the gap");
    assert_eq!(buffer[(arrow_x, line_y)].symbol(), "|");
    app.icon_mode = IconMode::Unicode;

    // Shrinking the terminal keeps the dialog inside it, either still
    // adjacent to the card or centered without an arrow.
    let buffer = render_to_buffer(&mut app, 60, 20);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Agent Progress"), "{text}");
    let dialog = app.dashboard_checklist_dialog.as_ref().unwrap();
    let rendered = dialog.rendered.unwrap();
    let card = dialog.target.card_area;
    assert!(rendered.right() <= 60 && rendered.bottom() <= 20);
    let adjacent = rendered.y == card.bottom() + 2
        || card.y == rendered.bottom() + 2
        || rendered.x == card.right() + 2
        || card.x == rendered.right() + 2;
    if !adjacent {
        for glyph in ["↑", "↓", "←", "→"] {
            assert!(!text.contains(glyph), "fallback arrow {glyph} in {text}");
        }
    }
}

#[test]
fn dashboard_checklist_dialog_tracks_live_progress_resize_and_clamps_scroll() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = (0..40)
        .map(|i| Entry {
            text: format!("Item {i}"),
            status: if i == 0 {
                Status::Completed
            } else if i == 1 {
                Status::Active
            } else {
                Status::Pending
            },
        })
        .collect();
    let (mut app, key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    let (app_tx, log_tx) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 168, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    click_dashboard_checklist(&mut app, hit);
    let _ = render_to_buffer(&mut app, 168, 40);
    let rendered_before = app
        .dashboard_checklist_dialog
        .as_ref()
        .unwrap()
        .rendered
        .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        10
    );

    // Live in-memory progress updates render in place and keep the scroll.
    {
        let active = app.active_tasks.get_mut(&key).unwrap();
        active.progress.context = Some(Context {
            used: 84,
            capacity: Some(100),
        });
        active.progress.entries[1].status = Status::Completed;
        active.progress.entries[12].text = "renamed-live-item".into();
    }
    let text = render_to_text(&mut app, 168, 40);
    assert!(text.contains("ctx 84%"), "{text}");
    assert!(text.contains("renamed-live-item"), "{text}");
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        10
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 168, 40);
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("84 / 100 tokens"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_buffer(&mut app, 168, 40);
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        10
    );

    // Resizing moves the anchor and popup while preserving the scroll.
    let text = render_to_text(&mut app, 168, 24);
    let dialog = app.dashboard_checklist_dialog.as_ref().unwrap();
    assert!(dialog.rendered.is_some_and(|area| area != rendered_before));
    assert_eq!(dialog.scroll.offset, 10, "{text}");

    // End clamps through the renderer on the next frame.
    app.handle_key(
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        usize::MAX
    );
    let text = render_to_text(&mut app, 168, 36);
    assert!(text.contains("Item 39"), "{text}");
    let offset = app
        .dashboard_checklist_dialog
        .as_ref()
        .unwrap()
        .scroll
        .offset;
    assert!(offset <= 40, "offset {offset}");
    assert!(offset > 10, "offset {offset}");

    // Shrinking the checklist clamps the retained scroll back into range.
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .progress
        .entries
        .truncate(3);
    let text = render_to_text(&mut app, 168, 36);
    assert!(text.contains("Item 2"), "{text}");
    let dialog = app
        .dashboard_checklist_dialog
        .as_ref()
        .expect("dialog stays");
    assert_eq!(dialog.scroll.offset, 0);
}

#[test]
fn dashboard_checklist_dialog_opens_for_grouped_child() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (parent, first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    second.metadata.labels = vec![
        "implementation".into(),
        "verification".into(),
        "review".into(),
    ];
    let parent_id = parent.metadata.id;
    let second_id = second.metadata.id;
    let key = insert_scheduler_task(
        &mut app,
        &second,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.recent_tasks = vec![parent, first, second];
    let active = app.active_tasks.get_mut(&key).unwrap();
    active.progress.context = Some(Context {
        used: 63,
        capacity: Some(100),
    });
    active.progress.entries = vec![
        Entry {
            text: "second-child-done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "second-child-current".into(),
            status: Status::Active,
        },
    ];
    app.open_core_tab(MainView::Dashboard);
    let (app_tx, log_tx) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 180, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    assert_eq!(hit.task_id, Some(second_id));
    click_dashboard_checklist(&mut app, hit);
    let dialog = app
        .dashboard_checklist_dialog
        .as_ref()
        .expect("dialog opens");
    assert_eq!(
        dialog.target.selection,
        TaskCardSelection::Recent(parent_id)
    );
    assert_eq!(dialog.target.task_id, Some(second_id));
    assert_eq!(
        dialog.target.source,
        DashboardProgressSource::ActiveTask(key)
    );
    let text = render_to_text(&mut app, 180, 40);
    assert!(text.contains("second-child-done"), "{text}");
    assert!(text.contains("second-child-current"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("63 / 100 tokens"), "{text}");
    assert!(!text.contains("first-child-done"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dashboard_checklist_dialog.is_none());
}

#[test]
fn dashboard_checklist_dialog_opens_for_chat_without_context() {
    use crate::agent_progress::{Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let title = "Review changes";
    let record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        title.into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    let record_id = record.id;
    let mut chat = codex_session_stub(title);
    chat.session_id = record_id;
    chat.progress.entries = vec![
        Entry {
            text: "Read changes".into(),
            status: Status::Completed,
        },
        Entry {
            text: "Review changes".into(),
            status: Status::Active,
        },
    ];
    app.interactive_sessions = vec![record];
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.open_core_tab(MainView::Dashboard);
    let (app_tx, log_tx) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 140, 30);
    let hit = app.layout.dashboard_checklist_hits[0];
    assert_eq!(hit.source, DashboardProgressSource::ChatSession(record_id));
    click_dashboard_checklist(&mut app, hit);
    let dialog = app
        .dashboard_checklist_dialog
        .as_ref()
        .expect("dialog opens");
    assert_eq!(
        dialog.target.source,
        DashboardProgressSource::ChatSession(record_id)
    );
    assert_eq!(dialog.target.task_id, Some(record_id));
    let text = render_to_text(&mut app, 140, 30);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(text.contains("Checklist   1/2"), "{text}");
    assert!(text.contains("Read changes"), "{text}");
    assert!(text.contains("Review changes"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dashboard_checklist_dialog.is_none());
}

#[test]
fn dashboard_checklist_dialog_opens_for_ask_continuation() {
    use crate::agent_progress::{Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let mut metadata = TaskMetadata::new(
        "ask",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "Original".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "ask".into(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/01-ask.md".into()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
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
    let run_id = metadata.id;
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: task_root(&root, run_id),
    }];
    let record = dashboard_ask_conversation(
        &root,
        run_id,
        InteractiveSessionStatus::Running,
        OffsetDateTime::now_utc(),
    );
    let chat_id = record.id;
    let mut chat = codex_session_stub("Follow-up");
    chat.session_id = chat_id;
    chat.ask = Some(super::super::ask_chat::AskKey {
        task: run_id,
        sequence: 1,
    });
    chat.progress.entries = vec![
        Entry {
            text: "ask-done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "ask-current".into(),
            status: Status::Active,
        },
    ];
    app.interactive_sessions = vec![record];
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.open_core_tab(MainView::Dashboard);
    let (app_tx, log_tx) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 160, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    assert_eq!(hit.task_id, Some(run_id));
    assert_eq!(hit.source, DashboardProgressSource::ChatSession(chat_id));
    click_dashboard_checklist(&mut app, hit);
    let dialog = app
        .dashboard_checklist_dialog
        .as_ref()
        .expect("dialog opens");
    assert_eq!(dialog.target.task_id, Some(run_id));
    let text = render_to_text(&mut app, 160, 40);
    assert!(text.contains("ask-done"), "{text}");
    assert!(text.contains("ask-current"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dashboard_checklist_dialog.is_none());
}

#[test]
fn dashboard_checklist_dialog_preserves_unfocused_split_pane() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = vec![
        Entry {
            text: "split-done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "split-current".into(),
            status: Status::Active,
        },
    ];
    let (mut app, _key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 10,
            capacity: Some(100),
        }),
    );
    let _guard = super::super::guarded_fs::forbid_io();
    app.open_core_tab(MainView::Settings);
    let _ = render_to_buffer(&mut app, 360, 40);
    app.split_active_pane_right();
    app.open_core_tab(MainView::Dashboard);
    let _ = render_to_buffer(&mut app, 360, 40);
    assert_eq!(app.layout.dashboard_checklist_hits.len(), 2);
    let left_pane_id = app
        .layout
        .dashboard_checklist_hits
        .iter()
        .min_by_key(|hit| hit.area.x)
        .unwrap()
        .pane_id;
    app.focus_pane(left_pane_id);
    let focused_pane = app.active_pane_id;
    app.focus_pane = FocusPane::Composer;
    let tab_before = app.active_pane_tab_id();
    let selection_before = app.selected_task_card;
    let unfocused_hit = app
        .layout
        .dashboard_checklist_hits
        .iter()
        .find(|hit| hit.pane_id != focused_pane)
        .copied()
        .expect("checklist hit in the unfocused pane");
    click_dashboard_checklist(&mut app, unfocused_hit);
    let dialog = app
        .dashboard_checklist_dialog
        .as_ref()
        .expect("dialog opens");
    assert_eq!(dialog.target.pane_id, unfocused_hit.pane_id);
    assert_eq!(dialog.target.tab_id, unfocused_hit.tab_id);
    assert_eq!(app.active_pane_id, focused_pane);
    assert_eq!(app.active_pane_tab_id(), tab_before);
    assert_eq!(app.selected_task_card, selection_before);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    let text = render_to_text(&mut app, 360, 40);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(text.contains("split-current"), "{text}");
}

#[test]
fn dashboard_checklist_dialog_dismissal_paths_consume_clicks() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = (0..12)
        .map(|i| Entry {
            text: format!("step {i}"),
            status: if i == 11 {
                Status::Active
            } else {
                Status::Pending
            },
        })
        .collect();
    let (mut app, key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    let record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Chat card".into(),
        root.clone(),
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    let record_id = record.id;
    let mut chat = codex_session_stub("Chat card");
    chat.session_id = record_id;
    chat.progress.entries = (0..3)
        .map(|i| Entry {
            text: format!("chat step {i}"),
            status: Status::Pending,
        })
        .collect();
    app.interactive_sessions = vec![record];
    app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.open_core_tab(MainView::Dashboard);
    let (app_tx, log_tx) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 180, 40);
    let workflow_hit = app
        .layout
        .dashboard_checklist_hits
        .iter()
        .find(|hit| hit.source == DashboardProgressSource::ActiveTask(key))
        .copied()
        .expect("workflow checklist hit");
    let chat_hit = app
        .layout
        .dashboard_checklist_hits
        .iter()
        .find(|hit| hit.source == DashboardProgressSource::ChatSession(record_id))
        .copied()
        .expect("chat checklist hit");
    let workflow_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Active(k)) if *k == key),
    );

    let reopen = |app: &mut TuiApp| {
        click_dashboard_checklist(app, workflow_hit);
        assert!(app.dashboard_checklist_dialog.is_some());
        let _ = render_to_buffer(app, 180, 40);
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .rendered
            .unwrap()
    };
    let click = |app: &mut TuiApp, x: u16, y: u16| {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    };

    // Clicks inside the dialog are inert.
    app.selected_task_card = Some(TaskCardSelection::Session(record_id));
    let rendered = reopen(&mut app);
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    click(
        &mut app,
        rendered.x + rendered.width / 2,
        rendered.y + rendered.height / 2,
    );
    assert!(app.dashboard_checklist_dialog.is_some());
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        1
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Session(record_id))
    );

    // Clicking the original label again dismisses and consumes the click.
    click(&mut app, workflow_hit.area.x, workflow_hit.area.y);
    assert!(app.dashboard_checklist_dialog.is_none());
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        workflow_hit.area.x,
        workflow_hit.area.y,
    ));
    assert!(app.dashboard_checklist_dialog.is_none());
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Session(record_id))
    );

    // Clicking another card dismisses without selecting it.
    let _ = reopen(&mut app);
    app.selected_task_card = Some(TaskCardSelection::Active(key));
    let chat_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Session(id)) if *id == record_id),
    );
    click(&mut app, chat_card.area.x + 2, chat_card.area.y + 1);
    assert!(app.dashboard_checklist_dialog.is_none());
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        chat_card.area.x + 2,
        chat_card.area.y + 1,
    ));
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Active(key)));

    // Clicking outside on the same card dismisses without selecting it.
    let _ = reopen(&mut app);
    app.selected_task_card = Some(TaskCardSelection::Session(record_id));
    click(&mut app, workflow_card.area.x, workflow_card.area.y);
    assert!(app.dashboard_checklist_dialog.is_none());
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Session(record_id))
    );

    // Clicking another checklist label dismisses instead of switching.
    let _ = reopen(&mut app);
    click(&mut app, chat_hit.area.x, chat_hit.area.y);
    assert!(app.dashboard_checklist_dialog.is_none());
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Session(record_id))
    );

    // Escape dismisses.
    let _ = reopen(&mut app);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dashboard_checklist_dialog.is_none());
}

#[test]
fn dashboard_checklist_dialog_closes_when_label_hidden_or_source_removed() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = vec![
        Entry {
            text: "only".into(),
            status: Status::Completed,
        },
        Entry {
            text: "next".into(),
            status: Status::Active,
        },
    ];
    let (mut app, key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 168, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    click_dashboard_checklist(&mut app, hit);
    let _ = render_to_buffer(&mut app, 168, 40);
    assert!(app.dashboard_checklist_dialog.is_some());

    // A waiting task hides the label, so the dialog closes on the next frame.
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .queued_live_questions
        .push_back(super::super::active_task::LiveUserQuestion {
            explain: None,
            step_id: "step".into(),
            question: "Continue?".into(),
            options: Vec::new(),
            kind: HarnessQuestionKind::Clarification,
            restored_indices: Vec::new(),
        });
    let _ = render_to_buffer(&mut app, 168, 40);
    assert!(app.layout.dashboard_checklist_hits.is_empty());
    assert!(app.dashboard_checklist_dialog.is_none());

    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .queued_live_questions
        .clear();
    let _ = render_to_buffer(&mut app, 168, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    click_dashboard_checklist(&mut app, hit);
    let _ = render_to_buffer(&mut app, 168, 40);
    assert!(app.dashboard_checklist_dialog.is_some());

    // Removing the source closes the dialog on the next frame.
    app.active_tasks.remove(&key);
    let _ = render_to_buffer(&mut app, 168, 40);
    assert!(app.dashboard_checklist_dialog.is_none());
}

#[test]
fn dashboard_checklist_dialog_closes_when_grouped_child_changes() {
    use crate::agent_progress::{Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let first_id = first.metadata.id;
    let second_id = second.metadata.id;
    let second_key = insert_scheduler_task(
        &mut app,
        &second,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.recent_tasks = vec![parent, first, second];
    app.active_tasks
        .get_mut(&second_key)
        .unwrap()
        .progress
        .entries = vec![Entry {
        text: "second-live".into(),
        status: Status::Active,
    }];
    app.open_core_tab(MainView::Dashboard);
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 180, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    assert_eq!(hit.task_id, Some(second_id));
    click_dashboard_checklist(&mut app, hit);
    let _ = render_to_buffer(&mut app, 180, 40);
    assert!(app.dashboard_checklist_dialog.is_some());
    drop(_guard);

    // Activating the first child makes it the displayed child, so the
    // original target no longer matches and the dialog closes.
    app.recent_tasks
        .iter_mut()
        .find(|run| run.metadata.id == first_id)
        .unwrap()
        .metadata
        .status = TaskStatus::Running;
    let first_run = app
        .recent_tasks
        .iter()
        .find(|run| run.metadata.id == first_id)
        .unwrap()
        .clone();
    let first_key = insert_scheduler_task(
        &mut app,
        &first_run,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.active_tasks
        .get_mut(&first_key)
        .unwrap()
        .progress
        .entries = vec![Entry {
        text: "first-live".into(),
        status: Status::Active,
    }];
    let _guard = super::super::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 180, 40);
    assert_eq!(app.layout.dashboard_checklist_hits.len(), 1, "{text}");
    assert_eq!(
        app.layout.dashboard_checklist_hits[0].task_id,
        Some(first_id),
        "{text}"
    );
    assert!(app.dashboard_checklist_dialog.is_none());
}

#[test]
fn dashboard_checklist_dialog_guarded_cold_and_warm_input() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = (0..40)
        .map(|i| Entry {
            text: format!("step {i}"),
            status: Status::Pending,
        })
        .collect();
    let (mut app, _key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    let (app_tx, log_tx) = test_channels();
    reset_projection_load_counts();
    let guard = super::super::guarded_fs::forbid_io();
    // Cold path: first render, opening click and keys stay in memory.
    let _ = render_to_buffer(&mut app, 168, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dashboard_checklist_dialog.is_some());
    let _ = render_to_buffer(&mut app, 168, 40);
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 168, 40);
    assert!(text.contains("Agent Progress"), "{text}");
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        1
    );
    app.handle_paste("ignored").unwrap();
    assert!(app.composer.prompt.is_empty());

    // Resize invalidates the cached rectangle; the next frame re-anchors
    // and keeps the scroll, and warm frames rebuild the identical hit.
    handle_terminal_event(&mut app, &app_tx, &log_tx, Event::Resize(120, 36)).unwrap();
    assert!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .rendered
            .is_none()
    );
    let _ = render_to_buffer(&mut app, 120, 36);
    let dialog = app.dashboard_checklist_dialog.as_ref().unwrap();
    assert!(dialog.rendered.is_some());
    assert_eq!(dialog.scroll.offset, 1);
    let hits = app.layout.dashboard_checklist_hits.clone();
    let _ = render_to_buffer(&mut app, 120, 36);
    assert_eq!(app.layout.dashboard_checklist_hits, hits);
    assert_eq!(
        app.dashboard_checklist_dialog
            .as_ref()
            .unwrap()
            .scroll
            .offset,
        1
    );
    assert_eq!(projection_load_count(), 0);
    drop(guard);
}

#[test]
fn dashboard_checklist_dialog_dismisses_before_workflow_progress_line() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = vec![
        Entry {
            text: "workflow-step".into(),
            status: Status::Active,
        },
        Entry {
            text: "workflow-next".into(),
            status: Status::Pending,
        },
    ];
    let (mut app, key, run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    let (app_tx, log_tx) = test_channels();
    app.open_core_tab(MainView::Settings);
    let _ = render_to_buffer(&mut app, 340, 45);
    app.split_active_pane_right();
    app.open_core_tab(MainView::Dashboard);
    let tab_id = app.push_tab(MainTabKind::ActiveTask(
        super::super::tasks::active_task_tab(Some(key), "implement".into(), Some(run_id)),
    ));
    app.active_tasks.get_mut(&key).unwrap().tab_id = Some(tab_id);
    app.activate_tab_by_id(tab_id);
    let _ = render_to_buffer(&mut app, 340, 45);
    let dashboard_pane_id = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.tab_id != Some(tab_id))
        .unwrap()
        .id;
    app.focus_pane(dashboard_pane_id);
    let _ = render_to_buffer(&mut app, 340, 45);
    let checklist_hit = app
        .layout
        .dashboard_checklist_hits
        .iter()
        .find(|hit| hit.pane_id == dashboard_pane_id)
        .copied()
        .expect("dashboard checklist hit");
    let workflow_hit = app
        .layout
        .progress_hits
        .iter()
        .find_map(|(hit, owner)| (*owner == tab_id).then_some(*hit))
        .expect("workflow progress hit");

    click_dashboard_checklist(&mut app, checklist_hit);
    assert!(app.dashboard_checklist_dialog.is_some());
    assert!(app.progress_dialog.is_none());
    let _ = render_to_buffer(&mut app, 340, 45);

    // The dismissal click is consumed instead of opening Agent Progress.
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        workflow_hit.x,
        workflow_hit.y,
    ));
    assert!(app.dashboard_checklist_dialog.is_none());
    assert!(app.progress_dialog.is_none());

    // The next click reaches the workflow progress line as before.
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        workflow_hit.x,
        workflow_hit.y,
    ));
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    let text = render_to_text(&mut app, 340, 45);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(text.contains("workflow-step"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.progress_dialog.is_none());
}

#[test]
fn chat_progress_line_stays_informational_beside_dashboard_checklist() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Informational".into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    let mut chat = codex_session_stub("Informational");
    chat.session_id = record.id;
    chat.progress.context = Some(Context {
        used: 42,
        capacity: Some(100),
    });
    chat.progress.entries = vec![
        Entry {
            text: "chat-done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "chat-current".into(),
            status: Status::Active,
        },
    ];
    app.interactive_sessions = vec![record];
    let chat_tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    let _guard = super::super::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 140, 30);
    assert!(text.contains("Checklist 1/2"), "{text}");
    assert!(app.layout.progress_hits.is_empty());
    assert!(app.layout.dashboard_checklist_hits.is_empty());
    let content = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.tab_id == Some(chat_tab_id))
        .unwrap()
        .content;
    app.focus_pane = FocusPane::Composer;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        content.x + 1,
        content.y,
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(app.dashboard_checklist_dialog.is_none());
    assert!(app.progress_dialog.is_none());
}

#[test]
fn dashboard_checklist_adjacent_readings_keep_card_click_behavior() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = vec![
        Entry {
            text: "done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "next".into(),
            status: Status::Active,
        },
    ];
    let (mut app, key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    app.active_tasks.get_mut(&key).unwrap().progress.apply(
        crate::agent_progress::acp_tool(
            "call",
            &serde_json::json!({"title": "launch_subagent"}),
            false,
        )
        .unwrap(),
    );
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 168, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    assert!(buffer_to_text(&buffer).contains("Agents 1 · ctx 42%"));
    assert!(buffer_to_text(&buffer).contains("└ 1/2"));
    let cell_starting = |text: &str| {
        let width = usize::from(buffer.area.width);
        let y = hit.area.y;
        (0..width.saturating_sub(text.len()))
            .find(|x| {
                *x as u16 >= hit.area.x.saturating_sub(24)
                    && text
                        .chars()
                        .enumerate()
                        .all(|(i, ch)| buffer[(*x as u16 + i as u16, y)].symbol() == ch.to_string())
            })
            .expect("reading cell") as u16
    };
    let agents_x = cell_starting("Agents");
    let ctx_x = cell_starting("ctx");
    let tab_before = app.active_pane_tab_id();

    // Clicking the context reading itself behaves like an ordinary card
    // click: it selects the card on release and never opens the dialog.
    app.selected_task_card = None;
    app.mouse.last_click = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        ctx_x + 1,
        hit.area.y,
    ));
    assert!(app.dashboard_checklist_dialog.is_none());
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        ctx_x + 1,
        hit.area.y,
    ));
    assert!(app.dashboard_checklist_dialog.is_none());
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Active(key)));
    assert_eq!(app.active_pane_tab_id(), tab_before);

    // The Agents reading and the separator beside the checklist do the same.
    for x in [agents_x + 1, hit.area.right()] {
        app.selected_task_card = None;
        app.mouse.last_click = None;
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            x,
            hit.area.y,
        ));
        assert!(app.dashboard_checklist_dialog.is_none());
        app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, hit.area.y));
        assert!(app.dashboard_checklist_dialog.is_none());
        assert_eq!(
            app.selected_task_card,
            Some(TaskCardSelection::Active(key)),
            "x={x}"
        );
        assert_eq!(app.active_pane_tab_id(), tab_before);
    }
}

#[test]
fn dashboard_checklist_dialog_stale_target_consumes_click_and_release() {
    use crate::agent_progress::{Context, Entry, Status};

    let (_temp, root) = temp_root();
    let entries = vec![
        Entry {
            text: "done".into(),
            status: Status::Completed,
        },
        Entry {
            text: "next".into(),
            status: Status::Active,
        },
    ];
    let (mut app, key, _run_id) = dashboard_checklist_workflow_app(
        &root,
        entries,
        Some(Context {
            used: 42,
            capacity: Some(100),
        }),
    );
    let (app_tx, log_tx) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    let _ = render_to_buffer(&mut app, 168, 40);
    let hit = app.layout.dashboard_checklist_hits[0];
    let card_hit = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Active(k)) if *k == key),
    );
    click_dashboard_checklist(&mut app, hit);
    let _ = render_to_buffer(&mut app, 168, 40);
    assert!(app.dashboard_checklist_dialog.is_some());

    // Release and repeat key events never reach the dialog body: a repeated
    // Escape does not close it and a released Down does not scroll it.
    let mut release = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    release.kind = KeyEventKind::Release;
    app.handle_key(release, &app_tx, &log_tx).unwrap();
    let mut repeat = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    repeat.kind = KeyEventKind::Repeat;
    app.handle_key(repeat, &app_tx, &log_tx).unwrap();
    let dialog = app.dashboard_checklist_dialog.as_ref().unwrap();
    assert_eq!(dialog.scroll.offset, 0);

    // Removing the source without an intervening frame makes the target
    // stale. The next click is consumed as a dismissal: it neither selects
    // the underlying card nor arms its release activation.
    app.active_tasks.remove(&key);
    app.selected_task_card = Some(TaskCardSelection::Active(key));
    let (x, y) = (card_hit.area.x + 2, card_hit.area.y + 1);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(app.dashboard_checklist_dialog.is_none());
    assert!(app.mouse.pending_dashboard_card_click.is_none());
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Active(key)));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, y));
    assert!(app.dashboard_checklist_dialog.is_none());
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Active(key)));
}

#[test]
fn dashboard_interactive_codex_session_turns_show_totals_details_and_pending() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let base = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
    let transcript = interactive_transcript_dir(&root).join("codex-session.md");
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, "transcript").unwrap();
    let transcript_path = transcript.clone();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Multi-turn session".to_owned(),
        root.clone(),
        Some(transcript),
        Vec::new(),
        Vec::new(),
        7,
    );
    record.status = InteractiveSessionStatus::Running;
    record.created_at = base;
    record.started_at = base;
    record.updated_at = base + time::Duration::seconds(100);
    record.turns = vec![
        InteractiveSessionTurnRecord {
            reply: None,
            approval: None,
            explanation_usage: Vec::new(),
            requested_effort: None,
            effective_effort: None,
            steering: Vec::new(),
            acp_launch: None,
            implement_from_plan: false,
            index: 1,
            status: InteractiveSessionTurnStatus::Completed,
            turn_generation: Some(1),
            requested_model: Some("gpt-5.3-codex".to_owned()),
            requested_service_tier: Some("standard".into()),
            effective_service_tier: Some("default".into()),
            started_at: Some(base),
            completed_at: Some(base + time::Duration::seconds(60)),
            usage: StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
            request_usage: Vec::new(),
        },
        InteractiveSessionTurnRecord {
            reply: None,
            approval: None,
            explanation_usage: Vec::new(),
            requested_effort: None,
            effective_effort: None,
            steering: Vec::new(),
            acp_launch: None,
            implement_from_plan: false,
            index: 2,
            status: InteractiveSessionTurnStatus::Completed,
            turn_generation: Some(2),
            requested_model: Some("gpt-5.3-codex".to_owned()),
            requested_service_tier: Some("fast".into()),
            effective_service_tier: Some("default".into()),
            started_at: Some(base + time::Duration::seconds(70)),
            completed_at: Some(base + time::Duration::seconds(100)),
            usage: StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
            request_usage: Vec::new(),
        },
        InteractiveSessionTurnRecord {
            reply: None,
            approval: None,
            explanation_usage: Vec::new(),
            requested_effort: None,
            effective_effort: None,
            steering: Vec::new(),
            acp_launch: None,
            implement_from_plan: false,
            index: 3,
            status: InteractiveSessionTurnStatus::Pending,
            turn_generation: None,
            requested_model: Some("gpt-5.3-codex".to_owned()),
            requested_service_tier: Some("fast".into()),
            effective_service_tier: None,
            started_at: None,
            completed_at: None,
            usage: StepUsageMetrics::default(),
            request_usage: Vec::new(),
        },
    ];
    let session_id = record.id;
    app.interactive_sessions = vec![record];

    let text = render_to_text(&mut app, 120, 28);

    assert!(text.contains("Multi-turn session"), "{text}");
    assert!(text.contains("1m30s"), "{text}");
    assert!(text.contains("$3.50"), "{text}");
    assert!(text.contains("Codex  →"), "{text}");
    assert!(!text.contains("turn 1 →"), "{text}");
    assert!(text.contains("turn 2"), "{text}");
    assert!(text.contains("turn 3"), "{text}");
    assert!(!text.contains(" · speed "), "{text}");
    assert!(text.contains("1m00s"), "{text}");
    assert!(text.contains("30s"), "{text}");
    assert!(text.contains("$1.75"), "{text}");
    assert!(!text.contains("$--"), "{text}");

    let turn_hit = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Session(id),
                step_index: 1,
            } if *id == session_id
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        turn_hit.area.x,
        turn_hit.area.y,
    ));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::File(file)) if file.path == transcript_path
    ));
}

#[test]
fn dashboard_interactive_session_without_turns_uses_zero_unavailable_metrics() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let base = OffsetDateTime::now_utc() - time::Duration::seconds(60);
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Legacy session".to_owned(),
        root.clone(),
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    record.status = InteractiveSessionStatus::Completed;
    record.created_at = base;
    record.started_at = base;
    record.updated_at = base + time::Duration::seconds(60);
    record.completed_at = Some(base + time::Duration::seconds(60));
    record.turns.clear();
    app.interactive_sessions = vec![record];

    let text = render_to_text(&mut app, 100, 36);

    assert!(text.contains("Legacy session"), "{text}");
    assert!(text.contains("Antigravity"), "{text}");
    assert!(!text.contains("turn 1"), "{text}");
    assert!(text.contains("0s"), "{text}");
    assert!(!text.contains("1m00s"), "{text}");
    assert!(text.contains("$--"), "{text}");
}

#[test]
fn dashboard_interactive_turns_truncate_to_first_ellipsis_and_latest() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let base = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(3);
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Many turns".to_owned(),
        root.clone(),
        None,
        Vec::new(),
        Vec::new(),
        7,
    );
    record.status = InteractiveSessionStatus::Running;
    record.created_at = base;
    record.started_at = base;
    record.updated_at = base;
    record.turns = (1..=10)
        .map(|index| InteractiveSessionTurnRecord {
            reply: None,
            approval: None,
            explanation_usage: Vec::new(),
            requested_effort: None,
            effective_effort: None,
            steering: Vec::new(),
            acp_launch: None,
            implement_from_plan: false,
            index,
            status: InteractiveSessionTurnStatus::Pending,
            turn_generation: None,
            requested_model: Some("gpt-5.3-codex".to_owned()),
            requested_service_tier: None,
            effective_service_tier: None,
            started_at: None,
            completed_at: None,
            usage: StepUsageMetrics::default(),
            request_usage: Vec::new(),
        })
        .collect();
    app.interactive_sessions = vec![record];

    let text = render_to_text(&mut app, 100, 36);

    assert!(text.contains("Codex →"), "{text}");
    assert!(!text.contains("turn 1 →"), "{text}");
    assert!(text.contains("..."), "{text}");
    assert!(text.contains("turn 10"), "{text}");
    assert!(!text.contains("turn 2"), "{text}");
}

#[test]
fn dashboard_cached_done_order_refreshes_when_finish_timestamps_change() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let now = OffsetDateTime::now_utc();
    let created_at = now - time::Duration::hours(10);

    let mut first = dashboard_recent_task(&root, "first done", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut first,
        Some(now - time::Duration::hours(5)),
        created_at,
        now - time::Duration::hours(1),
    );
    set_dashboard_card_completion_time(&mut first, now - time::Duration::hours(1));
    let first_id = first.metadata.id;
    let mut second = dashboard_recent_task(&root, "second done", TaskStatus::Completed);
    set_dashboard_card_sort_times(
        &mut second,
        Some(now - time::Duration::hours(4)),
        created_at,
        now - time::Duration::hours(2),
    );
    set_dashboard_card_completion_time(&mut second, now - time::Duration::hours(2));
    let second_id = second.metadata.id;
    let chat = completed_dashboard_session(
        &root,
        "Third done chat",
        now - time::Duration::hours(6),
        now - time::Duration::hours(3),
    );
    let chat_id = chat.id;

    app.recent_tasks = vec![first, second];
    app.interactive_sessions = vec![chat];
    let render_order = |app: &mut TuiApp| {
        render_to_buffer(app, 220, 80);
        dashboard_card_selections_in_visual_order(app, TaskDetailHitScope::Dashboard)
    };
    assert_eq!(
        render_order(&mut app),
        vec![
            TaskCardSelection::Recent(first_id),
            TaskCardSelection::Recent(second_id),
            TaskCardSelection::Session(chat_id),
        ]
    );

    set_dashboard_card_completion_time(&mut app.recent_tasks[0], now - time::Duration::hours(4));
    assert_eq!(
        render_order(&mut app),
        vec![
            TaskCardSelection::Recent(second_id),
            TaskCardSelection::Session(chat_id),
            TaskCardSelection::Recent(first_id),
        ]
    );

    app.interactive_sessions[0].completed_at = Some(now - time::Duration::minutes(30));
    assert_eq!(
        render_order(&mut app),
        vec![
            TaskCardSelection::Session(chat_id),
            TaskCardSelection::Recent(second_id),
            TaskCardSelection::Recent(first_id),
        ]
    );

    mark_recent_task_committed_at(&mut app.recent_tasks[1], now - time::Duration::seconds(30));
    assert_eq!(
        render_order(&mut app),
        vec![
            TaskCardSelection::Recent(second_id),
            TaskCardSelection::Session(chat_id),
            TaskCardSelection::Recent(first_id),
        ]
    );

    app.recent_tasks[1]
        .metadata
        .git_commit
        .as_mut()
        .unwrap()
        .committed_at = now - time::Duration::hours(10);
    assert_eq!(
        render_order(&mut app),
        vec![
            TaskCardSelection::Session(chat_id),
            TaskCardSelection::Recent(first_id),
            TaskCardSelection::Recent(second_id),
        ]
    );
}

#[test]
fn dashboard_runner_queued_active_task_appears_under_queued() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let stale_running = dashboard_recent_task(&root, "runner slot wait", TaskStatus::Running);
    app.recent_tasks = vec![stale_running.clone()];
    let task_key = insert_scheduler_task(
        &mut app,
        &stale_running,
        super::super::scheduler::ActiveTaskPhase::Queued,
    );

    let buffer = render_to_buffer(&mut app, 180, 34);
    let text = buffer_to_text(&buffer);
    let queued_heading = text_position(&buffer, "Queued").expect("queued heading");
    let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Active(key)) if *key == task_key
        )
    });

    assert!(queued_heading.1 < card.area.y);
    assert!(!text.contains("Active"));
}

#[test]
fn checkout_gate_cold_and_warm_dashboard_uses_projected_wait() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let task = dashboard_recent_task(&root, "checkout wait", TaskStatus::Queued);
    app.dashboard_task_projections
        .entry(task.metadata.id)
        .or_default()
        .git_wait = Some("Waiting for Git commit abc (workspace)".to_owned());
    app.recent_tasks = vec![task];
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 180, 34);
        assert!(buffer_to_text(&buffer).contains("Waiting for Git commit abc"));
    }
}

#[test]
fn dashboard_empty_state_distinguishes_filtered_history() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "old-completed", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(13);
    app.recent_tasks = vec![run];

    let text = render_to_text(&mut app, 120, 24);

    assert!(text.contains("No dashboard tasks in the last 1h"));
    assert!(!text.contains("No workflow tasks yet"));
    assert!(text.contains('█'));
    assert!(text.contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
}

#[test]
fn dashboard_empty_state_shows_wordmark_version_and_filtered_messages() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let version = format!("v{} beta", env!("CARGO_PKG_VERSION"));
    app.palette.accent = Color::Rgb(200, 100, 50);
    app.palette.muted = Color::Rgb(11, 22, 33);

    let text = render_to_text(&mut app, 130, 32);
    assert!(text.contains("Tasks"));
    assert!(text.contains(&version));
    assert!(text.contains('█'));
    assert!(!text.contains("No workflow tasks yet"));
    assert!(!text.contains("No dashboard tasks"));

    let buffer = render_to_buffer(&mut app, 130, 32);
    let block = (0..buffer.area.width)
        .find_map(|x| {
            (0..buffer.area.height)
                .find(|y| buffer[(x, *y)].symbol() == "█")
                .map(|y| (x, y))
        })
        .expect("wordmark block cell");
    let cell = &buffer[block];
    assert!(cell.modifier.contains(Modifier::BOLD));
    let Color::Rgb(red, green, blue) = cell.fg else {
        panic!("wordmark color was not RGB: {:?}", cell.fg);
    };
    assert!((170..=200).contains(&red), "{red}");
    assert!((85..=100).contains(&green), "{green}");
    assert!((43..=50).contains(&blue), "{blue}");
    let (version_x, version_y) = text_position(&buffer, &version).unwrap();
    let version_cell = &buffer[(version_x, version_y)];
    assert_eq!(version_cell.fg, app.palette.muted);
    assert!(!version_cell.modifier.contains(Modifier::BOLD));

    app.dashboard_max_age_hours = 0;
    app.dashboard_max_age_hours_config = Some(0);
    let mut backlog = dashboard_recent_task(&root, "backlog-hidden", TaskStatus::Backlog);
    backlog.metadata.updated_at = OffsetDateTime::now_utc();
    app.recent_tasks = vec![backlog];
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains(&version));
    assert!(text.contains('█'));
    assert!(text.contains("No dashboard tasks"));
    assert!(!text.contains("No workflow tasks yet"));

    app.dashboard_max_age_hours = 1;
    app.dashboard_max_age_hours_config = Some(1);
    let mut old = dashboard_recent_task(&root, "old-completed", TaskStatus::Completed);
    old.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(13);
    app.recent_tasks = vec![old];
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains(&version));
    assert!(text.contains('█'));
    assert!(text.contains("No dashboard tasks in the last 1h"));
    assert!(!text.contains("No workflow tasks yet"));

    app.icon_mode = IconMode::Ascii;
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains(&version));
    assert!(text.contains('#'));
    assert!(!text.contains('█'));
    assert!(text.contains("No dashboard tasks in the last 1h"));
}

#[test]
fn dashboard_empty_state_layout_and_deadlines_perform_no_io() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    app.open_core_tab(MainView::Dashboard);
    let _guard = super::super::guarded_fs::forbid_io();
    let now = Instant::now();

    use super::super::dashboard::empty_state::{WordmarkTier, wordmark_rows};
    for (width, height, tier) in [
        (80, 24, WordmarkTier::Standard),
        (120, 24, WordmarkTier::Standard),
        (130, 32, WordmarkTier::Large),
        (160, 40, WordmarkTier::ExtraLarge),
    ] {
        let cold = render_to_text(&mut app, width, height);
        for row in wordmark_rows(tier, IconMode::Unicode) {
            assert!(cold.contains(&row));
        }
        let stationary = |text: String| text.replace(['✦', '✧', '·'], " ");
        assert_eq!(
            stationary(cold),
            stationary(render_to_text(&mut app, width, height))
        );
    }
    let text = render_to_text(&mut app, 120, 28);
    assert!(text.contains(&format!("v{} beta", env!("CARGO_PKG_VERSION"))));
    assert!(app.dashboard_empty_wordmark_animating);
    assert_eq!(
        app.next_animation_redraw_at(now),
        Some(now + Duration::from_millis(250))
    );

    drop(_guard);
    app.split_active_pane_right();
    let _split_guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let split = render_to_text(&mut app, 120, 24);
        assert!(split.contains(&format!("v{} beta", env!("CARGO_PKG_VERSION"))));
        assert!(split.contains(&wordmark_rows(WordmarkTier::Small, IconMode::Unicode)[0]));
    }

    let palette = ThemePalette::default_theme();
    for (width, height) in [(40, 9), (40, 6), (15, 5), (5, 20)] {
        let stack = super::super::dashboard::empty_state::build_empty_dashboard_stack(
            Rect::new(0, 0, width, height),
            Some("No dashboard tasks in the last 1h"),
            IconMode::Unicode,
            palette,
            Duration::from_millis(1_200),
        );
        assert!(stack.height <= height);
    }
    assert_eq!(
        super::super::dashboard::empty_state::wordmark_rows(
            super::super::dashboard::empty_state::WordmarkTier::Standard,
            IconMode::Ascii
        )
        .len(),
        7
    );
    assert_eq!(
        super::super::dashboard::empty_state::pulse_brightness_percent(Duration::from_millis(
            1_200
        )),
        94
    );
    assert_eq!(
        super::super::dashboard::empty_state::version_label(),
        format!("v{} beta", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn archived_tasks_show_old_completed_delivery_complete_tasks_only() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let old = OffsetDateTime::now_utc() - time::Duration::hours(13);
    let recent = OffsetDateTime::now_utc() - time::Duration::minutes(30);
    let mut archived = dashboard_recent_task(&root, "archived-completed", TaskStatus::Completed);
    archived.metadata.updated_at = old;
    let archived_id = archived.metadata.id;
    let mut fresh = dashboard_recent_task(&root, "fresh-completed", TaskStatus::Completed);
    fresh.metadata.updated_at = recent;
    let mut visible_running = dashboard_recent_task(&root, "old-running", TaskStatus::Running);
    visible_running.metadata.updated_at = old;
    let mut failed = dashboard_recent_task(&root, "old-failed", TaskStatus::Failed);
    failed.metadata.updated_at = old;
    let mut stopped = dashboard_recent_task(&root, "old-stopped", TaskStatus::Stopped);
    stopped.metadata.updated_at = old;
    app.recent_tasks = vec![archived, fresh, visible_running, failed, stopped];
    app.open_core_tab(MainView::ArchivedTasks);

    let text = render_to_text(&mut app, 160, 30);
    let archived_card = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                if *id == archived_id
        )
    });

    assert!(text.contains("Archived-completed"));
    assert!(!text.contains("Fresh-completed"));
    assert!(!text.contains("Old-running"));
    assert!(!text.contains("Old-failed"));
    assert!(!text.contains("Old-stopped"));
    assert!(archived_card.area.width > 0);
}

#[test]
fn archived_tasks_require_completed_delivery_complete_tasks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);

    let mut read_only = dashboard_recent_task(&root, "old read only", TaskStatus::Completed);
    read_only.metadata.updated_at = old;
    let read_only_id = read_only.metadata.id;

    let mut apply_ready = dashboard_recent_task(&root, "old apply ready", TaskStatus::Completed);
    apply_ready.metadata.updated_at = old;
    let apply_ready_id = apply_ready.metadata.id;
    write_dashboard_final_patch(&apply_ready);

    let mut committed = dashboard_recent_task(&root, "old committed patch", TaskStatus::Completed);
    write_dashboard_final_patch(&committed);
    mark_recent_task_committed(&mut committed);
    committed.metadata.updated_at = old;
    let committed_id = committed.metadata.id;

    let mut pull_request =
        dashboard_recent_task(&root, "old pull request patch", TaskStatus::Completed);
    write_dashboard_final_patch(&pull_request);
    mark_recent_task_committed(&mut pull_request);
    mark_recent_task_pull_request(&mut pull_request);
    pull_request.metadata.updated_at = old;
    let pull_request_id = pull_request.metadata.id;

    let no_patch_mutating =
        completed_mutating_recent_task_without_final_patch(&root, "old no patch mutating", old);
    let no_patch_mutating_id = no_patch_mutating.metadata.id;

    let mut failed = dashboard_recent_task(&root, "old failed", TaskStatus::Failed);
    failed.metadata.updated_at = old;
    let failed_id = failed.metadata.id;

    let mut stopped = dashboard_recent_task(&root, "old stopped", TaskStatus::Stopped);
    stopped.metadata.updated_at = old;
    let stopped_id = stopped.metadata.id;

    app.recent_tasks = vec![
        read_only,
        apply_ready,
        committed,
        pull_request,
        no_patch_mutating,
        failed,
        stopped,
    ];
    project_fixture_tasks(&mut app);

    let dashboard_ids = dashboard_card_recent_ids(&app.dashboard_cards());
    let archived_ids = dashboard_card_recent_ids(&app.archived_task_cards());

    assert!(archived_ids.contains(&read_only_id));
    assert!(archived_ids.contains(&committed_id));
    assert!(archived_ids.contains(&pull_request_id));
    assert!(archived_ids.contains(&no_patch_mutating_id));
    assert!(!archived_ids.contains(&apply_ready_id));
    assert!(!archived_ids.contains(&failed_id));
    assert!(!archived_ids.contains(&stopped_id));

    assert!(dashboard_ids.contains(&apply_ready_id));
    assert!(dashboard_ids.contains(&failed_id));
    assert!(dashboard_ids.contains(&stopped_id));
    assert!(!dashboard_ids.contains(&read_only_id));
    assert!(!dashboard_ids.contains(&committed_id));
    assert!(!dashboard_ids.contains(&pull_request_id));
    assert!(!dashboard_ids.contains(&no_patch_mutating_id));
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
fn archived_task_card_favorite_action_toggles_with_mouse_and_keyboard() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    let old = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let mut run = dashboard_recent_task(&root, "archive star target", TaskStatus::Completed);
    run.metadata.updated_at = old;
    let task_id = run.metadata.id;
    let run = persist_dashboard_recent_task(&root, run);
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::ArchivedTasks);

    let buffer = render_to_buffer(&mut app, 130, 28);
    let card = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    assert_card_text_omits_favorite_label(&buffer, &card);
    let favorite = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Favorite(false),
            } if *id == task_id
        )
    });
    assert_eq!(favorite.area.y, card.area.y.saturating_add(1));
    assert_eq!(favorite.area.width, 1);
    assert_eq!(
        favorite.area.x,
        card.area
            .x
            .saturating_add(card.area.width)
            .saturating_sub(3)
            .saturating_sub(favorite.area.width)
    );
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "f");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        favorite.area.x,
        favorite.area.y,
    ));

    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert!(metadata.favorite);
    assert_eq!(metadata.updated_at, old);
    assert!(app.archived_task_cards().is_empty());
    assert_eq!(app.archived_task_card, None);
    app.open_core_tab(MainView::Dashboard);
    let buffer = render_to_buffer(&mut app, 130, 28);
    assert!(text_position(&buffer, "Favorite").is_some());
    assert!(text_position(&buffer, "Done").is_none());
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(task_id))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );

    let metadata: TaskMetadata = read_json(task_metadata_path(&task_root(&root, task_id))).unwrap();
    assert!(!metadata.favorite);
    assert_eq!(metadata.updated_at, old);
    assert!(dashboard_card_recent_ids(&app.archived_task_cards()).contains(&task_id));
}

#[test]
fn chat_favorite_survives_restart_and_preserves_record_fields() {
    let (_temp, root) = temp_root();
    let mut record = persist_chat_record(
        &root,
        InteractiveHarness::Antigravity,
        "persistent chat star",
        InteractiveSessionStatus::Running,
    );
    let turn = record.push_running_turn(Some("gemini-4-neon-low".to_owned()), None);
    record.update_turn_usage(
        Some(turn),
        StepUsageMetrics {
            tokens_read: 200,
            tokens_written: 50,
            ..StepUsageMetrics::default()
        },
        Vec::new(),
    );
    record.mark_terminal(InteractiveSessionStatus::Completed);
    let updated_at = OffsetDateTime::now_utc() - time::Duration::minutes(5);
    record.updated_at = updated_at;
    save_interactive_session(&root, &record).unwrap();
    let session_id = record.id;
    let before = serde_json::to_value(&record).unwrap();

    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.interactive_sessions = vec![record.clone()];
    app.selected_task_card = Some(TaskCardSelection::Session(session_id));
    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );

    let stored: serde_json::Value =
        read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
    assert_eq!(stored["favorite"], serde_json::json!(true));
    let mut stored_without_favorite = stored.clone();
    stored_without_favorite
        .as_object_mut()
        .unwrap()
        .remove("favorite");
    assert_eq!(stored_without_favorite, before);
    assert_eq!(
        app.interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap()
            .live_tab_id,
        Some(7)
    );
    assert_eq!(
        app.interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap()
            .updated_at,
        updated_at
    );
    drop(app);

    let mut restarted = test_app(root.clone());
    restarted.icon_mode = IconMode::Ascii;
    let loaded = restarted
        .interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .unwrap();
    assert!(loaded.favorite);
    assert_eq!(loaded.updated_at, updated_at);
    assert_eq!(loaded.turns.len(), 1);
    assert_eq!(loaded.turns[0].usage.tokens_read, 200);
    restarted.selected_task_card = Some(TaskCardSelection::Session(session_id));
    let buffer = render_to_buffer(&mut restarted, 130, 28);
    let favorite =
        dashboard_session_favorite_hit(&restarted, TaskDetailHitScope::Dashboard, session_id, true);
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "*");
    drive_core_tab_key(
        &mut restarted,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );
    let stored_without_favorite: serde_json::Value =
        read_json(interactive_session_metadata_path(&root, session_id)).unwrap();
    assert!(stored_without_favorite.get("favorite").is_none());
    assert_eq!(stored_without_favorite, before);
    drop(restarted);

    let legacy = test_app(root.clone());
    assert!(
        !legacy
            .interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap()
            .favorite
    );
}

#[test]
fn chat_favorite_failed_write_keeps_state_and_surfaces_error() {
    let (_temp, root) = temp_root();
    let record = persist_chat_record(
        &root,
        InteractiveHarness::Codex,
        "failing chat star",
        InteractiveSessionStatus::Completed,
    );
    let session_id = record.id;
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.interactive_sessions = vec![record];
    app.selected_task_card = Some(TaskCardSelection::Session(session_id));
    let path = interactive_session_metadata_path(&root, session_id);
    let expected_path = path.as_std_path().to_path_buf();
    let _fault = set_before_persist_fault_hook(move |path| {
        if path == expected_path {
            anyhow::bail!("injected chat favorite failure");
        }
        Ok(())
    });

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("injected chat favorite failure")),
        "{:?}",
        app.error_message
    );
    assert!(
        app.interactive_session_warning
            .as_deref()
            .is_some_and(|message| message.contains("Interactive session save failed")),
        "{:?}",
        app.interactive_session_warning
    );
    assert!(
        !app.interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap()
            .favorite
    );
    let stored: InteractiveSessionRecord = read_json(&path).unwrap();
    assert!(!stored.favorite);
    let buffer = render_to_buffer(&mut app, 130, 28);
    let favorite =
        dashboard_session_favorite_hit(&app, TaskDetailHitScope::Dashboard, session_id, false);
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "f");
}

#[test]
fn chat_favorite_title_uses_each_icon_mode_and_narrow_card_layout() {
    for (mode, open, filled) in [
        (IconMode::Ascii, "f", "*"),
        (IconMode::Unicode, "☆", "★"),
        (IconMode::Nerd, "\u{f006}", "\u{f005}"),
    ] {
        let (_temp, root) = temp_root();
        let record = persist_chat_record(
            &root,
            InteractiveHarness::Codex,
            "a narrow but still clearly titled standalone chat favorite",
            InteractiveSessionStatus::Completed,
        );
        let session_id = record.id;
        let (mut app, _, _) = test_app_with_channels(root.clone());
        app.icon_mode = mode;
        app.dashboard_max_age_hours = 1;
        app.dashboard_max_age_hours_config = Some(1);
        app.interactive_sessions = vec![record];
        app.selected_task_card = Some(TaskCardSelection::Session(session_id));

        let buffer = render_to_buffer(&mut app, 40, 28);
        let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
            matches!(
                kind,
                MainContentHitKind::DashboardCard(TaskCardSelection::Session(id))
                    if *id == session_id
            )
        });
        let favorite =
            dashboard_session_favorite_hit(&app, TaskDetailHitScope::Dashboard, session_id, false);
        assert_eq!(favorite.area.y, card.area.y.saturating_add(1));
        assert_eq!(favorite.area.width, 1);
        assert_eq!(
            favorite.area.x,
            card.area
                .x
                .saturating_add(card.area.width)
                .saturating_sub(3)
                .saturating_sub(favorite.area.width)
        );
        assert!(favorite.area.x >= card.area.x);
        assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), open);

        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            favorite.area.x,
            favorite.area.y,
        ));
        let buffer = render_to_buffer(&mut app, 40, 28);
        let favorite =
            dashboard_session_favorite_hit(&app, TaskDetailHitScope::Dashboard, session_id, true);
        assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), filled);
    }
}

#[test]
fn chat_favorite_cards_render_cold_and_warm_without_io() {
    let (_temp, root) = temp_root();
    let mut starred = persist_chat_record(
        &root,
        InteractiveHarness::OpenCode,
        "starred without io",
        InteractiveSessionStatus::Completed,
    );
    starred.favorite = true;
    save_interactive_session(&root, &starred).unwrap();
    let mut old = persist_chat_record(
        &root,
        InteractiveHarness::Codex,
        "archived without io",
        InteractiveSessionStatus::Completed,
    );
    let old_time = OffsetDateTime::now_utc() - time::Duration::hours(24);
    old.updated_at = old_time;
    old.completed_at = Some(old_time);
    save_interactive_session(&root, &old).unwrap();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.dashboard_max_age_hours = 1;
    app.dashboard_max_age_hours_config = Some(1);
    app.open_core_tab(MainView::Dashboard);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 130, 30);
            assert!(text_position(&buffer, "Favorite").is_some());
        }
    }
    app.open_core_tab(MainView::ArchivedTasks);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 130, 30);
            let text = buffer_to_text(&buffer);
            assert!(
                text_position(&buffer, "Archived without io").is_some(),
                "{text}"
            );
        }
    }
}

#[test]
fn stale_chat_projection_does_not_replace_favorite_toggle() {
    let (_temp, root) = temp_root();
    let record = persist_chat_record(
        &root,
        InteractiveHarness::OpenCode,
        "stale favorite chat",
        InteractiveSessionStatus::Completed,
    );
    let session_id = record.id;
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.interactive_sessions = vec![record.clone()];
    app.selected_task_card = Some(TaskCardSelection::Session(session_id));
    let stale_generation = app.task_dashboard_projection.begin_refresh().unwrap();

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
    );
    let stale_snapshot = TaskDashboardSnapshot {
        interactive_sessions: vec![record],
        ..TaskDashboardSnapshot::default()
    };
    app.handle_projection_message(
        TuiProjectionMessage::TaskDashboard {
            generation: stale_generation,
            result: Ok(Box::new(stale_snapshot)),
        },
        None,
    );
    assert!(
        app.interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap()
            .favorite
    );

    let current_generation = app.task_dashboard_projection.begin_refresh().unwrap();
    let fresh_snapshot = TaskDashboardSnapshot {
        interactive_sessions: load_interactive_sessions(&app.state_dir).unwrap(),
        ..TaskDashboardSnapshot::default()
    };
    app.handle_projection_message(
        TuiProjectionMessage::TaskDashboard {
            generation: current_generation,
            result: Ok(Box::new(fresh_snapshot)),
        },
        None,
    );
    assert!(
        app.interactive_sessions
            .iter()
            .find(|record| record.id == session_id)
            .unwrap()
            .favorite
    );
}

#[test]
fn folded_subtask_group_favorite_action_toggles_parent_task() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let parent_id = parent.metadata.id;
    let second_id = second.metadata.id;
    app.recent_tasks = vec![first, parent, second];

    let buffer = render_to_buffer(&mut app, 150, 32);
    let card = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == parent_id
        )
    });
    assert_card_text_omits_favorite_label(&buffer, &card);
    let favorite = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Favorite(false),
            } if *id == parent_id
        )
    });
    assert_eq!(favorite.area.y, card.area.y.saturating_add(1));
    assert_eq!(favorite.area.width, 1);
    assert_eq!(
        favorite.area.x,
        card.area
            .x
            .saturating_add(card.area.width)
            .saturating_sub(3)
            .saturating_sub(favorite.area.width)
    );
    assert_eq!(buffer[(favorite.area.x, favorite.area.y)].symbol(), "☆");
    let badge = text_position_in_row(&buffer, "2/3", favorite.area.y).expect("subtask badge");
    assert_eq!(
        badge.0.saturating_add("2/3".len() as u16),
        favorite.area.x.saturating_sub(1)
    );
    assert_eq!(
        buffer[(favorite.area.x.saturating_sub(1), favorite.area.y)].symbol(),
        " "
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        favorite.area.x,
        favorite.area.y,
    ));

    let parent_metadata: TaskMetadata =
        read_json(task_metadata_path(&task_root(&root, parent_id))).unwrap();
    let child_metadata: TaskMetadata =
        read_json(task_metadata_path(&task_root(&root, second_id))).unwrap();
    assert!(parent_metadata.favorite);
    assert!(!child_metadata.favorite);
}

#[test]
fn metadata_pending_active_task_card_omits_favorite_action() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    let (task_key, _) = seed_active_task_tab(&mut app, "metadata pending");
    app.open_core_tab(MainView::Dashboard);

    let text = render_to_text(&mut app, 120, 28);

    assert!(text.contains(" a abort "), "{text}");
    assert!(!text.contains(" fav "), "{text}");
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Favorite(false)
    ));
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Favorite(true)
    ));
}

#[test]
fn archived_tasks_l_shortcut_does_not_open_label_editor_for_card() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    let mut archived = dashboard_recent_task(&root, "archived-card", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    archived.metadata.labels = vec!["review".to_owned()];
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![archived];
    app.open_core_tab(MainView::ArchivedTasks);

    let buffer = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&buffer);
    let action_hit_texts = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                ..
            } if id == archived_id && hit.scope == TaskDetailHitScope::ArchivedTasks => Some(
                buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width),
            ),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        app.archived_task_card,
        Some(TaskCardSelection::Recent(archived_id))
    );
    assert!(text.contains("#review"));
    assert!(!text.contains(" l label "));
    assert!(!action_hit_texts.is_empty());
    assert!(
        action_hit_texts
            .iter()
            .all(|hit_text| !hit_text.contains("label"))
    );

    drive_core_tab_key(
        &mut app,
        MainView::ArchivedTasks,
        KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.task_label_editor.is_none());
}

#[test]
fn archived_tasks_blocked_run_is_not_resume_eligible_and_r_refreshes() {
    let (_temp, root) = temp_root();
    let run = reworkable_git_conflict_blocked_task(&root);
    let task_id = run.metadata.id;
    let (mut app, app_tx, _) = test_app_with_channels(root);
    app.recent_tasks = vec![run.clone()];
    app.archived_task_card = Some(TaskCardSelection::Recent(task_id));

    assert!(dashboard_task_card_resume_action_available(&run));
    assert!(!archived_task_card_resume_action_available(&run));

    app.activate_archived_task_card_action(
        TaskCardSelection::Recent(task_id),
        DashboardCardAction::Resume,
        &app_tx,
    );

    assert!(app.active_tasks.is_empty());
    assert_eq!(
        app.error_message.as_deref(),
        Some("select a stopped, failed, or waiting task")
    );

    app.error_message = None;
    drive_core_tab_key(
        &mut app,
        MainView::ArchivedTasks,
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
    );

    assert!(app.active_tasks.is_empty());
    assert!(app.error_message.is_none());
    assert_eq!(
        app.status_message.as_deref(),
        Some("project state refreshed")
    );
}

#[test]
fn archived_task_card_mouse_actions_update_archive_selection_only() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let fresh = dashboard_recent_task(&root, "fresh-dashboard", TaskStatus::Completed);
    let fresh_id = fresh.metadata.id;
    let mut archived = dashboard_recent_task(&root, "archived-cleanup", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![fresh, archived];
    app.selected_task_card = Some(TaskCardSelection::Recent(fresh_id));
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 140, 30);
    let cleanup = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Cleanup,
            } if *id == archived_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cleanup.area.x,
        cleanup.area.y,
    ));

    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(fresh_id))
    );
    assert_eq!(
        app.archived_task_card,
        Some(TaskCardSelection::Recent(archived_id))
    );
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::CleanupSelected { task_id }) if *task_id == archived_id
    ));
}

#[test]
fn archived_task_cleanup_action_defers_confirmation_until_dashboard_reveal() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut archived = dashboard_recent_task(&root, "archived-cleanup", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![archived];
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 140, 30);
    let cleanup = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Cleanup,
            } if *id == archived_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        cleanup.area.x,
        cleanup.area.y,
    ));

    let text = render_to_text(&mut app, 140, 30);
    assert!(text.contains("Confirmation waiting"), "{text}");
    assert!(!text.contains("Confirm cleanup?"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.composer_dialog_notice_hit.is_some());
    assert!(app.layout.confirmation_button_hits.is_empty());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::ArchivedTasks))
    ));

    app.reveal_pending_modal_dialogs();
    let text = render_to_text(&mut app, 140, 30);
    assert!(text.contains("Confirm cleanup?"), "{text}");
    assert!(text.contains("[ Confirm ]"), "{text}");
    assert!(text.contains("[ Cancel ]"), "{text}");
    assert!(!text.contains("Confirmation waiting"), "{text}");
    assert!(
        confirmation_button_hit(&app, ConfirmationButton::Confirm)
            .area
            .width
            > 0
    );
    assert!(
        confirmation_button_hit(&app, ConfirmationButton::Cancel)
            .area
            .width
            > 0
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ));
}

#[test]
fn dashboard_task_delivery_queue_item_keeps_old_apply_ready_run_visible() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _) = test_app_with_channels(root.clone());
    app.icon_mode = IconMode::Ascii;
    let mut run = dashboard_recent_task(&root, "old queued", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let task_id = run.metadata.id;
    write_dashboard_final_patch(&run);
    write_task_delivery_queue_item(&root, task_id, QueueItemStatus::Interrupted);
    app.refresh_queue();
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);

    let text = render_to_text(&mut app, 160, 30);
    assert!(dashboard_card_recent_ids(&app.dashboard_cards()).contains(&task_id));
    assert!(!dashboard_card_recent_ids(&app.archived_task_cards()).contains(&task_id));
    assert!(text.contains("QUEUE-BLOCKED"), "{text}");
    assert!(text.contains(" o queue "), "{text}");
    assert!(!text.contains(" p apply "), "{text}");
    let queue = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Recent(id),
                action: DashboardCardAction::Queue,
            } if *id == task_id
        )
    });
    assert!(!dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(task_id),
        DashboardCardAction::Apply
    ));

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        queue.area.x,
        queue.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
}

#[test]
fn archived_task_card_double_click_opens_output_and_completed_step_previews_it() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut fresh = dashboard_recent_task(&root, "fresh-dashboard", TaskStatus::Completed);
    fresh.metadata.updated_at = OffsetDateTime::now_utc();
    let fresh_id = fresh.metadata.id;
    let mut archived = dashboard_recent_task(&root, "archived-output", TaskStatus::Completed);
    archived.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let archived_id = archived.metadata.id;
    app.recent_tasks = vec![fresh, archived];
    app.selected_task_card = Some(TaskCardSelection::Recent(fresh_id));
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 140, 30);
    let card = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == archived_id
        )
    });

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        card.area.x,
        card.area.y,
    ));

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == archived_id
    ));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(fresh_id))
    );

    app.open_core_tab(MainView::ArchivedTasks);
    // Opening output split the workspace. Leave room for the steps in both panes.
    render_to_text(&mut app, 140, 60);
    let step = main_hit_with_scope(&app, TaskDetailHitScope::ArchivedTasks, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardStepOutput {
                selection: TaskCardSelection::Recent(id),
                step_index: 0,
            } if *id == archived_id
        )
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        step.area.x,
        step.area.y,
    ));

    let text = render_to_text(&mut app, 140, 36);
    assert!(text.contains("Result unavailable"), "{text}");
    assert_eq!(
        app.archived_task_card,
        Some(TaskCardSelection::Recent(archived_id))
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::ArchivedTasks))
    ));
    let open = completion_result_button_hit(&app, CompletionResultDialogButton::OpenRun);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        open.area.x,
        open.area.y,
    ));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == archived_id
    ));
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(fresh_id))
    );
}

#[test]
fn dashboard_delivered_metadata_overrides_stale_failed_delivery_item() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.set_side_panel_visible(false);

    let running = dashboard_recent_task(&root, "alpha running", TaskStatus::Running);
    let running_id = running.metadata.id;
    let mut committed = dashboard_recent_task(&root, "beta committed", TaskStatus::Completed);
    let committed_id = committed.metadata.id;
    mark_recent_task_committed(&mut committed);
    write_dashboard_final_patch(&committed);
    write_task_delivery_queue_item(&root, committed_id, QueueItemStatus::Failed);
    app.refresh_queue();
    app.recent_tasks = vec![running, committed];

    let buffer = render_to_buffer(&mut app, 180, 32);
    let text = buffer_to_text(&buffer);
    let running_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == running_id),
    );
    let committed_card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::Dashboard,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == committed_id),
    );
    let done_heading = text_position(&buffer, "Done").expect("done heading");

    assert!(!text.contains("QUEUE-BLOCKED"), "{text}");
    assert!(running_card.area.y < done_heading.1);
    assert!(committed_card.area.y > done_heading.1);
}

#[test]
fn dashboard_task_delivery_queue_items_replace_apply_presentation() {
    for (queue_status, workflow_id, label, color) in [
        (
            QueueItemStatus::Pending,
            "queued pending",
            "GIT-QUEUED",
            ThemePalette::default().success,
        ),
        (
            QueueItemStatus::Running,
            "queued running",
            "APPLYING",
            ThemePalette::default().accent,
        ),
        (
            QueueItemStatus::Conflict,
            "queued conflict",
            "QUEUE-BLOCKED",
            ThemePalette::default().error,
        ),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, _) = test_app_with_channels(root.clone());
        app.icon_mode = IconMode::Ascii;
        app.set_side_panel_visible(false);
        let queued = dashboard_recent_task(&root, workflow_id, TaskStatus::Completed);
        let queued_id = queued.metadata.id;
        write_dashboard_final_patch(&queued);
        let applied = dashboard_recent_task(&root, "already applied", TaskStatus::Completed);
        let applied_id = applied.metadata.id;
        write_task_delivery_queue_item(&root, queued_id, queue_status);
        app.refresh_queue();
        app.recent_tasks = vec![queued, applied];
        app.selected_task_card = Some(TaskCardSelection::Recent(queued_id));

        let buffer = render_to_buffer(&mut app, 180, 32);
        let text = buffer_to_text(&buffer);
        let status = text_position(&buffer, label).expect("queue status label");
        let queued_card = main_hit_with_scope(
            &app,
            TaskDetailHitScope::Dashboard,
            |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == queued_id),
        );
        let applied_card = main_hit_with_scope(
            &app,
            TaskDetailHitScope::Dashboard,
            |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == applied_id),
        );
        let done_heading = text_position(&buffer, "Done").expect("done heading");

        assert_eq!(buffer[status].fg, color, "{label}");
        assert!(text.contains(" o queue "), "{text}");
        assert!(!text.contains(" p apply "), "{text}");
        assert!(dashboard_action_hit_exists(
            &app,
            TaskCardSelection::Recent(queued_id),
            DashboardCardAction::Queue
        ));
        assert!(!dashboard_action_hit_exists(
            &app,
            TaskCardSelection::Recent(queued_id),
            DashboardCardAction::Apply
        ));
        assert!(queued_card.area.y < done_heading.1, "{label}");
        assert!(applied_card.area.y > done_heading.1, "{label}");

        drive_core_tab_key(
            &mut app,
            MainView::Dashboard,
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
            &app_tx,
        );
        assert!(matches!(
            active_tab_kind(&app),
            Some(MainTabKind::Core(MainView::Queue))
        ));
    }
}

#[test]
fn dashboard_status_row_right_aligns_status_and_truncates_metadata_first() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(
        &root,
        "metadata should truncate first",
        TaskStatus::WaitingForUser,
    );
    run.metadata.updated_at = OffsetDateTime::from_unix_timestamp(86_400 * 365).unwrap();
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];

    let buffer = render_to_buffer(&mut app, 36, 24);
    let card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    let row = buffer_row_text(
        &buffer,
        card.area.y + 3,
        card.area.x + 1,
        card.area.width.saturating_sub(2),
    );

    assert!(row.trim_end().ends_with("WAITING-FOR-USER"));
    assert!(row.contains('…'));
    assert!(!row.starts_with("  waiting"));
}

#[test]
fn dashboard_arrow_keys_follow_row_major_grid() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _) = test_app_with_channels(root.clone());
    let ids = (0..8).map(|_| uuid::Uuid::new_v4()).collect::<Vec<_>>();
    app.recent_tasks = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let mut run =
                dashboard_recent_task(&root, &format!("nav-task-{index}"), TaskStatus::Completed);
            run.metadata.id = *id;
            run.task_dir = task_root(&root, *id);
            let now = OffsetDateTime::now_utc();
            let at = now - time::Duration::minutes(index as i64);
            set_dashboard_card_sort_times(&mut run, Some(at), now - time::Duration::hours(1), now);
            set_dashboard_card_completion_time(&mut run, at);
            run
        })
        .collect();
    app.selected_task_card = Some(TaskCardSelection::Recent(ids[0]));
    render_to_text(&mut app, 180, 34);
    let columns = app.dashboard_columns;
    assert!(columns >= 2);

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[1]))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[1 + columns]))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[columns]))
    );

    drive_core_tab_key(
        &mut app,
        MainView::Dashboard,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(ids[0]))
    );
}

#[test]
fn waiting_task_finish_resets_activity_and_dashboard_hides_idle() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "waiting");
    let task_id = write_task_with_status(
        &root,
        "waiting",
        TaskStatus::WaitingForUser,
        StepStatus::WaitingForUser,
        OffsetDateTime::now_utc(),
    );
    let task_dir = task_root(&root, task_id);

    send_rate_limit(&mut app, task_key, "plan", Some(Instant::now()));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Ok(crate::task_runner::TaskOutcome {
            task_id,
            status: TaskStatus::WaitingForUser,
            task_dir,
        }),
    }));

    assert!(app.active_tasks[&task_key].rate_limit_started_at.is_none());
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
    assert!(!debug.contains("idle "), "{debug}");
}

#[test]
fn running_step_dashboard_shows_idle_without_a_pending_prompt() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.set_side_panel_visible(false);
    let (key, _) = running_step_task_for_idle_test(&mut app, &root, "running timer");
    app.active_tasks.get_mut(&key).unwrap().last_activity_at =
        Some(OffsetDateTime::now_utc() - time::Duration::seconds(61));

    let cards = app.dashboard_cards();
    let card = cards
        .iter()
        .find(|card| card.selection == TaskCardSelection::Active(key))
        .expect("active card");
    let debug = format!("{card:?}");
    assert!(debug.contains("idle "), "{debug}");

    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .pending_live_question = Some(super::super::active_task::LiveUserQuestion {
        explain: None,
        step_id: "step".to_owned(),
        question: "Continue?".to_owned(),
        options: Vec::new(),
        kind: HarnessQuestionKind::Clarification,
        restored_indices: Vec::new(),
    });
    let cards = app.dashboard_cards();
    let debug = format!("{cards:?}");
    assert!(!debug.contains("idle "), "{debug}");
}

#[test]
fn dashboard_confirmation_precedes_pending_unprotected_question_owner() {
    let (_temp, root) = temp_root();
    let apply = dashboard_recent_task(&root, "apply owner", TaskStatus::Completed);
    let apply_id = apply.metadata.id;
    let waiting = waiting_question_task_with_id(
        &root,
        None,
        "waiting behind confirm",
        "ask",
        "Question blocked behind confirmation.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let waiting_id = waiting.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![apply, waiting];
    app.selected_task_card = Some(TaskCardSelection::Recent(waiting_id));
    app.confirmation = Some((
        "Queue final patch application?".to_owned(),
        ConfirmAction::ApplyFinal { task_id: apply_id },
    ));

    let text = render_to_text(&mut app, 180, 44);

    assert_eq!(app.visible_dashboard_user_question_dialog_owner(), None);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(apply_id))
    );
    assert!(text.contains("Queue final patch application?"));
    assert!(!text.contains("Question blocked behind confirmation."));
    assert!(dashboard_action_hit_exists(
        &app,
        TaskCardSelection::Recent(waiting_id),
        DashboardCardAction::Resume
    ));
}

#[test]
fn anchored_run_dialog_prefers_focused_dashboard_pane() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "focused dashboard owner",
        "confirm",
        "Approve in the focused pane?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_core_tab(MainView::Settings);
    let _ = render_to_buffer(&mut app, 220, 30);
    app.split_active_pane_right();
    app.open_core_tab(MainView::Dashboard);
    let _ = render_to_buffer(&mut app, 360, 30);
    let left_dashboard_pane = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                    if id == run.metadata.id
            )
        })
        .min_by_key(|hit| hit.area.x)
        .map(|hit| hit.pane_id)
        .expect("left dashboard pane");
    app.focus_pane(left_dashboard_pane);

    let buffer = render_to_buffer(&mut app, 360, 30);
    let card_hits = app
        .layout
        .main_content_hits
        .iter()
        .filter(|hit| {
            matches!(
                hit.kind,
                MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                    if id == run.metadata.id
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(card_hits.len(), 2);
    let focused_card = card_hits
        .iter()
        .find(|hit| hit.pane_id == left_dashboard_pane)
        .expect("focused dashboard card");

    assert!(
        !buffer[(focused_card.area.x, focused_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );
    let option = app.layout.user_question_option_hits[0].area;
    assert!(option.y > focused_card.area.bottom());
    assert_dashboard_connector_below(&buffer, focused_card.area, "↑│");
}

#[test]
fn blocked_checkpoint_stop_from_dashboard_keeps_task_blocked() {
    let (_temp, root) = temp_root();
    let run = reworkable_review_blocked_task(&root);
    let before_error = run
        .metadata
        .step("review")
        .unwrap()
        .error
        .clone()
        .expect("blocked reason");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    app.resume_selected_dashboard_task(&app_tx);
    render_to_text(&mut app, 120, 40);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(metadata.step("review").unwrap().status, StepStatus::Blocked);
    assert_eq!(
        metadata.step("review").unwrap().error.as_deref(),
        Some(before_error.as_str())
    );
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn completion_result_dialog_is_centered_when_dashboard_owner_is_unavailable() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_id, task_dir) =
        write_completed_ask_task(&root, "ask", "Unavailable owner", "# Centered result");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    app.recent_tasks.retain(|run| run.metadata.id != task_id);
    show_dashboard_for_modal(&mut app);
    let buffer = render_to_buffer(&mut app, 120, 28);
    let text = buffer_to_text(&buffer);
    let body = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .expect("completion result body");

    assert!(text.contains("Centered result"), "{text}");
    assert!(text.contains("[ Open run ]"), "{text}");
    assert!(text.contains("[ Continue ]"), "{text}");
    assert!(text.contains("[ Close ]"), "{text}");
    assert_eq!(
        body.dialog_area,
        centered_rect(
            body.dialog_area.width,
            body.dialog_area.height,
            Rect::new(0, 0, 120, 28)
        )
    );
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
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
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
            MouseEventKind::Up(MouseButton::Left),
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
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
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
            "01-implement/transcript.md".to_owned()
        )]
    );
    assert!(store.root().join("01-implement/transcript.md").is_file());

    let text = render_to_text(&mut app, 100, 18);
    assert!(text.contains("only attempt transcript"));
}

#[tokio::test(flavor = "current_thread")]
async fn dashboard_running_step_transcript_keeps_artifact_styles_and_scroll() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.set_side_panel_visible(false);
    app.icon_mode = IconMode::Ascii;
    app.composer.prompt = "inspect transcript styling".to_owned();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let (&task_key, active) = app
        .active_tasks
        .iter()
        .next()
        .expect("composer launched task");
    assert_admission_pending(active);
    // Drive the launched task's artifact writes synchronously, before yielding to the worker.
    let mut metadata = read_active_task_metadata(active);
    let store = ArtifactStore::open(&root, metadata.id).unwrap();
    let steps = metadata
        .steps
        .iter()
        .map(|step| step.id.clone())
        .collect::<Vec<_>>();
    let step_id = &steps[0];
    metadata.status = TaskStatus::Running;
    for id in &steps[..2] {
        let step = metadata.step_mut(id).unwrap();
        step.status = StepStatus::Running;
        step.attempts = 1;
        metadata.record_step_execution_start(id, 1, OffsetDateTime::now_utc());
    }
    write_json(store.metadata_path(), &metadata).unwrap();
    store.write_prompt(step_id, "step prompt").unwrap();
    write_test_execution_transcript(&store, &steps[1], "other execution transcript");
    let append = |event| {
        store
            .append_attempt_transcript_event(step_id, 1, &event)
            .unwrap()
    };
    append(TranscriptEvent::agent(
        "# Semantic heading\n\nRendered **bold text** with `inline code`.\n\n```rust\nfn semantic_probe() -> bool { true }\n```",
    ));
    append(
        TranscriptEvent::tool_output(
            Some("item/completed".to_owned()),
            Some("command".to_owned()),
            "folded command output",
        )
        .with_command(Some("styleprobe --check".to_owned()))
        .with_status(Some("exit 0".to_owned())),
    );
    app.handle_task_event(
        task_key,
        TaskEvent::StepStarted {
            task_id: metadata.id,
            step_id: step_id.clone(),
            worktree: None,
            transcript_path: None,
            transcript_boundary: 0,
        },
    );
    render_to_buffer(&mut app, 160, 36);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::DashboardStepOutput {
        selection: TaskCardSelection::Active(key), step_index: 0,
    } if *key == task_key)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    let tab_id = app.active_pane_tab_id().unwrap();
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::Task(tab)) if tab.task_id == metadata.id)
    );

    let styles = |buffer: &Buffer| {
        let mut styles = semantic_markdown_fixture_styles(buffer);
        styles.push(buffer_fragment_style(
            buffer,
            "$ styleprobe --check",
            "styleprobe",
        ));
        let (x, y) = buffer_fragment_position(buffer, "$ styleprobe --check", "$");
        let marker = &buffer[(x - 2, y)];
        styles.push((marker.fg, marker.modifier));
        styles
    };
    render_to_buffer(&mut app, 160, 36);
    assert!(app.toggle_first_visible_transcript_fold(tab_id));
    app.handle_task_output_key(tab_id, KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    let live = render_to_buffer(&mut app, 160, 36);
    let live_styles = styles(&live);
    assert_eq!(live_styles[0].0, app.palette.document().accent);
    assert!(live_styles[0].1.contains(Modifier::BOLD));
    assert!(live_styles[0].1.contains(Modifier::UNDERLINED));
    assert!(live_styles[1].1.contains(Modifier::BOLD));
    assert_ne!(live_styles[2].0, app.palette.text);
    assert_eq!(live_styles[3].0, app.palette.accent);
    assert!(live_styles[3].1.contains(Modifier::BOLD));
    assert_eq!(live_styles[4].0, app.palette.success);
    assert!(!buffer_to_text(&live).contains("folded command output"));

    // One long source line spans several viewports.
    append(TranscriptEvent::agent(format!(
        "{}first tail",
        "wrapped text ".repeat(400)
    )));
    assert!(render_to_text(&mut app, 160, 36).contains("first tail"));
    let prompt_index = app
        .task_output_state_for_tab(tab_id)
        .unwrap()
        .entries
        .iter()
        .position(
            |entry| matches!(entry, TaskOutputEntry::File { label, .. } if label == "prompt.md"),
        )
        .unwrap();
    app.activate_task_output_index(tab_id, prompt_index);
    assert!(render_to_text(&mut app, 160, 36).contains("step prompt"));
    append(TranscriptEvent::agent("\n\nnew tail while viewing prompt"));
    app.open_dashboard_task_step_output_tab(metadata.id, step_id);
    assert!(render_to_text(&mut app, 160, 36).contains("new tail while viewing prompt"));
    app.handle_task_output_key(tab_id, KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    let scrolled = render_to_buffer(&mut app, 160, 36);
    assert_eq!(styles(&scrolled), live_styles);
    let (x, y) = buffer_fragment_position(&scrolled, "$ styleprobe --check", "styleprobe");
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    append(TranscriptEvent::agent("\n\nsecond tail"));
    app.activate_task_output_index(tab_id, prompt_index);
    assert!(render_to_text(&mut app, 160, 36).contains("step prompt"));
    app.open_dashboard_task_step_output_tab(metadata.id, step_id);
    let expanded = render_to_text(&mut app, 160, 36);
    assert!(expanded.contains("folded command output"), "{expanded}");
    assert!(expanded.contains("Semantic heading"));
    assert!(!expanded.contains("second tail"));
    app.handle_task_output_key(tab_id, KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    assert!(render_to_text(&mut app, 160, 36).contains("second tail"));
    app.handle_task_output_key(tab_id, KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));

    metadata.step_mut(step_id).unwrap().status = StepStatus::Completed;
    metadata.complete_step_execution(1, OffsetDateTime::now_utc());
    write_json(store.metadata_path(), &metadata).unwrap();
    app.refresh_tasks();
    let completed = render_to_buffer(&mut app, 160, 36);
    let mut selected_styles = live_styles;
    for (_, style) in &mut selected_styles[3..] {
        style.insert(Modifier::REVERSED);
    }
    assert_eq!(styles(&completed), selected_styles);
    assert!(buffer_to_text(&completed).contains("folded command output"));
}

#[test]
fn dashboard_running_transcript_replays_raw_terminal_controls() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    let task_id = run.metadata.id;
    write_test_execution_transcript(&store, "plan", "# Progress\r\n\r\nChecking files\r\n");
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_dashboard_task_step_output_tab(task_id, "plan");
    let markdown = render_to_buffer(&mut app, 140, 30);
    assert!(!buffer_to_text(&markdown).contains("# Progress"));
    let (color, modifier) = buffer_fragment_style(&markdown, "Progress", "Progress");
    assert_eq!(color, app.palette.document().accent);
    assert!(modifier.contains(Modifier::BOLD | Modifier::UNDERLINED));

    write_test_execution_transcript(
        &store,
        "plan",
        "Checking files\r\x1b[2K\x1b[38;2;42;180;91mReady\x1b[0m\r\n",
    );
    let raw = render_to_buffer(&mut app, 140, 30);
    assert!(!buffer_to_text(&raw).contains("Checking files"));
    assert_eq!(
        buffer_fragment_style(&raw, "Ready", "Ready").0,
        Color::Rgb(42, 180, 91)
    );

    use crate::artifacts::TranscriptStreamKind::{Stderr, Stdout};
    write_test_execution_transcript(&store, "plan", "");
    store
        .append_attempt_transcript_segment("plan", 1, Stdout, "Checking files")
        .unwrap();
    assert!(render_to_text(&mut app, 140, 30).contains("Checking files"));
    store
        .append_attempt_transcript_segment("plan", 1, Stderr, "\r\x1b[2K\x1b[38;2;42;")
        .unwrap();
    store
        .append_attempt_transcript_segment("plan", 1, Stdout, "180;91mReady\x1b[0m\r\n")
        .unwrap();
    let marked = render_to_buffer(&mut app, 140, 30);
    let text = buffer_to_text(&marked);
    assert!(
        !text.contains("Checking files") && !text.contains("forgra:transcript"),
        "{text}"
    );
    assert_eq!(
        buffer_fragment_style(&marked, "Ready", "Ready").0,
        Color::Rgb(42, 180, 91)
    );
}

#[test]
fn dashboard_expanded_command_survives_transcript_preview_limit() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    let task_id = run.metadata.id;
    let command = |name: &str, body: String| {
        TranscriptEvent::tool_output(Some("item/completed".into()), Some("command".into()), body)
            .with_command(Some(name.into()))
            .with_status(Some("exit 0".into()))
    };
    let append = |event| {
        store
            .append_attempt_transcript_event("plan", 1, &event)
            .unwrap()
    };
    append(command("repeat", "earlier output".into()));
    append(command("padding", "x".repeat(60 * 1024)));
    append(command("repeat", "keep this command expanded".into()));
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_dashboard_task_step_output_tab(task_id, "plan");
    render_to_buffer(&mut app, 140, 30);
    let tab_id = app.active_pane_tab_id().unwrap();
    assert!(app.toggle_first_visible_transcript_fold(tab_id));
    let buffer = render_to_buffer(&mut app, 140, 30);
    let (x, _) = buffer_fragment_position(&buffer, "$ repeat", "repeat");
    let y = (0..buffer.area.height)
        .rev()
        .find(|&y| buffer_row_text(&buffer, y, 0, buffer.area.width).contains("$ repeat"))
        .unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    let expanded = render_to_text(&mut app, 140, 30);
    assert!(
        expanded.contains("keep this command expanded") && !expanded.contains("earlier output"),
        "{expanded}"
    );

    append(command(
        "more-output",
        "y".repeat(FILE_SIZE_LIMIT as usize - 26 * 1024),
    ));
    let text = render_to_text(&mut app, 140, 30);
    assert!(
        text.contains("Showing last") && text.contains("$ repeat"),
        "{text}"
    );
    assert!(text.contains("keep this command expanded"), "{text}");
    let record = encode_transcript_event(&TranscriptEvent::agent("final update")).unwrap();
    let (partial, rest) = record.split_at(record.find("final update").unwrap() + 5);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(store.transcript_artifact_path("plan"))
        .unwrap();
    file.write_all(partial.as_bytes()).unwrap();
    let pending = render_to_text(&mut app, 140, 30);
    assert!(pending.contains("keep this command expanded"), "{pending}");
    file.write_all(rest.as_bytes()).unwrap();
    let complete = render_to_text(&mut app, 140, 30);
    assert!(
        complete.contains("keep this command expanded") && complete.contains("final update"),
        "{complete}"
    );
}

#[test]
fn archived_tasks_alone_does_not_host_automatic_modal_dialogs() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::ArchivedTasks);
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let text = render_to_text(&mut app, 90, 24);

    assert!(!app.dashboard_visible_in_any_pane());
    assert!(app.archived_tasks_visible_in_any_pane());
    assert!(text.contains("Confirmation waiting"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.confirmation_button_hits.is_empty());
}

#[test]
fn dashboard_context_survives_live_questions() {
    use crate::agent_progress::{Context, Entry, Status, Update};
    use crate::harness_adapters::{HarnessQuestionKind, HarnessStreamEvent};
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    // Leave the cached task running until we simulate the worker publication.
    app.runtime_tx = Some(app_tx.clone());
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "test",
        "plan",
        "Choose?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH,
    );
    let id = run.metadata.id;
    run.metadata.status = TaskStatus::Running;
    run.metadata.labels = vec!["implementation".into(), "verification".into()];
    let key = insert_scheduler_task(&mut app, &run, super::super::ActiveTaskPhase::Running);
    app.recent_tasks = vec![run];
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.active_tasks.get_mut(&key).unwrap().live_answer_sender = Some(tx);
    let report = |app: &mut TuiApp, step: &str, update| {
        app.handle_task_event(
            key,
            TaskEvent::Harness(HarnessStreamEvent::Progress {
                step_id: step.into(),
                update,
            }),
        )
    };
    let context = |used| {
        Update::Context(Some(Context {
            used,
            capacity: Some(100),
        }))
    };
    let check = |app: &mut TuiApp, reading: &str| {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(app, 160, 40);
            assert!(text.contains(reading), "{text}");
            if app.active_tasks[&key].pending_live_question.is_some() {
                assert!(!text.contains("└ 0/1"), "{text}");
            }
        }
    };
    report(&mut app, "plan", context(42));
    check(&mut app, "ctx 42%");
    for (step, kind) in [
        ("plan", HarnessQuestionKind::Clarification),
        ("plan", HarnessQuestionKind::Clarification),
        ("implement", HarnessQuestionKind::AcpPermission),
    ] {
        if step == "implement" {
            app.handle_task_event(
                key,
                TaskEvent::StepStarted {
                    task_id: id,
                    step_id: step.into(),
                    worktree: None,
                    transcript_path: None,
                    transcript_boundary: 0,
                },
            );
            assert!(app.active_tasks[&key].progress.context.is_none());
            report(&mut app, step, context(42));
        }
        report(
            &mut app,
            step,
            Update::Checklist(vec![Entry {
                text: "Working".into(),
                status: Status::Active,
            }]),
        );
        check(&mut app, "└ 0/1");
        app.handle_task_event(
            key,
            TaskEvent::Harness(HarnessStreamEvent::UserQuestion {
                step_id: step.into(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: format!("Continue {step}?"),
                    kind,
                    options: vec![UserQuestionOption {
                        label: "Yes".into(),
                        description: String::new(),
                        recommended: true,
                    }],
                    restored_indices: Vec::new(),
                }
                .into(),
            }),
        );
        assert_eq!(app.recent_tasks[0].metadata.status, TaskStatus::Running);
        check(&mut app, "ctx 42%");
        app.recent_tasks[0].metadata.status = TaskStatus::WaitingForUser;
        check(&mut app, "ctx 42%");
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        check(&mut app, "ctx 42%");
        app.restore_dismissed_user_question(&UserQuestionKey::question(id, step));
        check(&mut app, "ctx 42%");
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        rx.try_recv().unwrap();
        if step == "plan" {
            report(&mut app, step, Update::AnswerContinuation);
        }
        app.recent_tasks[0].metadata.status = TaskStatus::Running;
        check(&mut app, "ctx 42%");
    }
    report(&mut app, "implement", context(84));
    check(&mut app, "ctx 84%");
}

#[test]
fn chat_effort_includes_ask_and_excludes_dashboard_workflows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    for mode in [ComposerMode::Interactive, ComposerMode::Workflow] {
        app.composer.mode = mode;
        app.composer.set_prompt("/effort".into());
        assert!(app.composer_slash_command_matches().is_empty());
    }
    let mut session = codex_session_stub("Ask");
    session.ask = Some(super::super::ask_chat::AskKey {
        task: session.session_id,
        sequence: 1,
    });
    app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    app.composer.set_prompt("/effort".into());
    assert_eq!(app.composer_slash_command_matches()[0].name, "/effort");
}

#[test]
fn chat_clear_recovers_failed_start_from_dashboard_in_split_pane() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        render_to_text(&mut app, 180, 45);
        app.split_active_pane_right();
        assert_eq!(app.pane_tree.leaf_count(), 2);
        let pane = app.active_pane_id;
        app.focus_pane = FocusPane::Composer;
        let old = app.active_pane_tab_id().unwrap();
        app.composer.set_prompt("first message".into());
        app.add_composer_png_attachment(composer_png_attachment("first.png", 2, 1, 8))
            .unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.handle_key(enter, &tx, &logs).unwrap();
        let session = app.focused_chat().unwrap().session_id;
        let cwd = app.focused_chat().unwrap().cwd.clone();
        let config = app.composer.config();
        assert!(!app.composer.has_chat_input());
        for c in "/cl".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        app.handle_key(enter, &tx, &logs).unwrap();
        let new = app.active_pane_tab_id().unwrap();
        assert_ne!(old, new);
        assert_eq!(app.active_pane_id, pane);
        assert_eq!(app.pane_tree.tab_ids_for_pane(pane).unwrap(), [new]);
        assert_eq!(app.pane_tree.leaf_count(), 2);
        assert_eq!(app.composer.config(), config);
        assert_eq!(app.focused_chat().unwrap().cwd, cwd);
        assert!(!app.composer.has_chat_input());
        assert_eq!(app.focus_pane, FocusPane::Composer);
        app.composer.set_prompt("new input".into());
        app.handle_codex_session_event(
            old,
            CodexSessionEvent::Failed {
                error: "startup failed".into(),
            },
        );
        assert_eq!(app.composer.prompt, "new input");
        assert!(app.pane_tree.pane_for_tab(old).is_none());
        assert!(app.composer.prompt_history.is_empty());
        app.open_interactive_session_card(session);
        assert_eq!(app.active_pane_tab_id(), Some(old));
        assert_eq!(app.composer.prompt, "first message");
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert_eq!(app.captured_chat_launches.as_ref().unwrap().len(), 1);
        app.activate_tab_by_id(new);
        assert_eq!(app.composer.prompt, "new input");
    }
}

#[test]
fn dashboard_hides_queue_state_and_high_risk_labels() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut item = test_queue_item("reset");
    if let QueueItemKind::GitCommand { args, .. } = &mut item.kind {
        *args = vec!["reset".to_owned(), "--hard".to_owned()];
    }
    app.queue_items = vec![item];

    let text = render_to_text(&mut app, 140, 34);
    assert!(!text.contains("high-risk"));
    assert!(!text.contains("Queue"));
    assert!(!text.contains("Queued"));

    app.queue_items[0].confirmed = true;
    let text = render_to_text(&mut app, 140, 34);
    assert!(!text.contains("high-risk"));
}

#[test]
fn dashboard_queue_warning_renders_one_inline_button_for_each_icon_mode() {
    let (_temp, root) = temp_root();
    let item = write_blocked_queue_item(&root);
    let mut app = test_app(root);
    app.git_warning = None;
    let short_id = &item.id.to_string()[..8];

    for (mode, icon) in [
        (IconMode::Unicode, "⚠"),
        (IconMode::Ascii, "!"),
        (IconMode::Nerd, "\u{f071}"),
    ] {
        app.icon_mode = mode;
        app.refresh_queue_lightweight();
        let buffer = render_to_buffer(&mut app, 160, 34);
        let text = buffer_to_text(&buffer);
        let line = format!(
            "{icon} [ Queue blocked ] at {short_id}: remote sync failed during rebase: remote rebase conflicted"
        );
        assert!(!text.contains("[ Open Queue ]"), "{text}");
        assert_eq!(text.matches("Queue blocked").count(), 1, "{text}");
        let (left, top) = text_position(&buffer, "Warnings").unwrap();
        let (x, y) = buffer_fragment_position(&buffer, &line, "[ Queue blocked ]");
        assert_eq!(y, top + 1);
        assert_eq!(buffer[(left - 1, y + 1)].symbol(), "└", "{text}");
        let hit = main_hit(&app, |kind| {
            matches!(kind, MainContentHitKind::WarningOpenQueue)
        });
        assert_eq!(buffer_area_text(&buffer, hit.area), "[ Queue blocked ]");
        assert_eq!(buffer[(left, y)].fg, app.palette.warning);
        assert_eq!(buffer[(x, y)].fg, app.palette.accent);
        assert_eq!(buffer[(hit.area.right() + 1, y)].fg, app.palette.warning);

        for column in [left, x - 1, hit.area.right(), hit.area.right() + 1] {
            app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), column, y));
            assert!(matches!(
                active_tab_kind(&app),
                Some(MainTabKind::Core(MainView::Dashboard))
            ));
        }
    }
}

#[test]
fn dashboard_queue_warning_buttons_use_first_two_words_without_an_icon() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    for (label, rest) in [
        ("Queue blocked", "at a1b2c3d4: tests failed"),
        ("Queue refresh", "failed: unavailable"),
        ("Task delivery", "reconciliation failed: unavailable"),
        ("Queue projection", "refresh failed: unavailable"),
    ] {
        app.queue_warning = Some(format!("{label} {rest}"));
        let buffer = render_to_buffer(&mut app, 140, 34);
        let button = format!("[ {label} ]");
        let line = format!("{button} {rest}");
        let (x, y) = buffer_fragment_position(&buffer, &line, &button);
        let hit = main_hit(&app, |kind| {
            matches!(kind, MainContentHitKind::WarningOpenQueue)
        });
        assert_eq!(hit.area, Rect::new(x, y, button.width() as u16, 1));
        assert_eq!(buffer[(x, y)].fg, app.palette.accent);
        assert_eq!(buffer[(hit.area.right() + 1, y)].fg, app.palette.warning);
    }
}

#[test]
fn archived_task_card_drag_selection_copies_visible_text() {
    let (_temp, root) = temp_root();
    let mut run = dashboard_recent_task(&root, "selectable archived card", TaskStatus::Completed);
    run.metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(24);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    let (app_tx, _) = mpsc::unbounded_channel();
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::ArchivedTasks);
    take_test_clipboard_text();

    render_to_text(&mut app, 140, 30);
    let card = main_hit_with_scope(
        &app,
        TaskDetailHitScope::ArchivedTasks,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
    );
    let title_y = card.area.y.saturating_add(1);
    let start_x = card.area.x.saturating_add(3);
    let end_x = start_x.saturating_add(9);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        start_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Drag(MouseButton::Left),
        end_x,
        title_y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, title_y));

    drive_core_tab_key(&mut app, MainView::ArchivedTasks, ctrl_key('c'), &app_tx);

    assert_eq!(take_test_clipboard_text().as_deref(), Some("Selectable"));
    assert_eq!(app.status_message.as_deref(), Some("copied card text"));
}

#[test]
fn running_delivery_schedules_animation_only_with_visible_dashboard() {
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
    assert_eq!(app.next_animation_redraw_at(now), None);
    app.open_core_tab(MainView::Dashboard);
    assert!(app.next_animation_redraw_at(now).is_some());
    app.queue_worker_active = false;
    assert!(app.next_animation_redraw_at(now).is_some());
}

#[test]
fn empty_dashboard_wordmark_animation_schedules_only_while_visible_and_drawn() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    app.terminal_focused = false;
    let now = Instant::now();
    app.open_core_tab(MainView::Dashboard);

    assert_eq!(app.next_animation_redraw_at(now), None);

    render_to_buffer(&mut app, 120, 28);
    assert!(app.dashboard_empty_wordmark_animating);
    assert_eq!(
        app.next_animation_redraw_at(now),
        Some(now + Duration::from_millis(250))
    );

    app.open_core_tab(MainView::Charts);
    assert_eq!(app.next_animation_redraw_at(now), None);
    app.open_core_tab(MainView::Dashboard);
    assert_eq!(
        app.next_animation_redraw_at(now),
        Some(now + Duration::from_millis(250))
    );

    let mut terminal = Terminal::new(TestBackend::new(20, 20)).unwrap();
    terminal
        .draw(|frame| {
            let pane = Rect::new(0, 0, 6, 10);
            app.render_dashboard_for_view(frame, pane, 1, 1, MainView::Dashboard, true);
        })
        .unwrap();
    assert!(!app.dashboard_empty_wordmark_animating);
    assert_eq!(app.next_animation_redraw_at(now), None);

    render_to_buffer(&mut app, 120, 28);
    assert!(app.dashboard_empty_wordmark_animating);
    clear_startup_tab(&mut app);
    assert_eq!(app.next_animation_redraw_at(now), None);

    app.open_core_tab(MainView::Dashboard);
    render_to_buffer(&mut app, 120, 28);
    assert!(app.dashboard_empty_wordmark_animating);
    app.recent_tasks = vec![dashboard_recent_task(
        &root,
        "card arrived",
        TaskStatus::Completed,
    )];
    render_to_buffer(&mut app, 120, 28);
    assert!(!app.dashboard_empty_wordmark_animating);
    assert_eq!(app.next_animation_redraw_at(now), None);
}

#[test]
fn visible_codex_session_question_opens_without_dashboard() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Visible session question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );
    let text = render_to_text(&mut app, 100, 24);

    assert!(!app.dashboard_visible_in_any_pane());
    assert!(text.contains("Visible session question?"), "{text}");
    assert!(app.modal_dialog_notice().is_none());
    assert!(matches!(
        app.pending_user_question_dialog().map(|dialog| dialog.key),
        Some(key) if key.codex_session_identity() == Some((tab_id, 1))
    ));
}

#[test]
fn visible_codex_session_question_does_not_host_latched_dashboard_modal() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let dashboard_text = render_to_text(&mut app, 100, 24);
    assert!(app.dashboard_visible_in_any_pane());
    assert!(dashboard_text.contains("[ Confirm ]"), "{dashboard_text}");

    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Visible session question?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerUserInput,
            answer_sender,
        },
    );

    let codex_text = render_to_text(&mut app, 100, 24);

    assert!(!app.dashboard_visible_in_any_pane());
    assert!(
        codex_text.contains("Visible session question?"),
        "{codex_text}"
    );
    assert!(!codex_text.contains("[ Confirm ]"), "{codex_text}");
    assert!(app.confirmation.is_some());
}

#[test]
fn interactive_session_tabs_insert_into_dashboard_pane() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    render_to_text(&mut app, 140, 30);
    let dashboard_pane = app
        .pane_tree
        .pane_for_tab(
            app.tabs
                .iter()
                .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
                .unwrap()
                .id,
        )
        .unwrap();
    let tab_id = app.next_tab_id;

    app.push_tab_with_id_dashboard_pane(
        tab_id,
        MainTabKind::CodexSession(Box::new(codex_session_stub("Codex session"))),
    );

    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert_eq!(app.active_pane_id, dashboard_pane);
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::CodexSession(_))
    ));
}

#[test]
fn dashboard_pane_insertion_creates_dashboard_when_absent() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    assert!(
        app.tabs
            .iter()
            .all(|tab| !matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
    );
    let tab_id = app.next_tab_id;

    app.push_tab_with_id_dashboard_pane(
        tab_id,
        MainTabKind::CodexSession(Box::new(codex_session_stub("Antigravity session"))),
    );

    let dashboard_tab = app
        .tabs
        .iter()
        .find(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        .expect("dashboard tab");
    let dashboard_pane = app.pane_tree.pane_for_tab(dashboard_tab.id).unwrap();
    assert_eq!(app.active_pane_id, dashboard_pane);
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(
        app.pane_tree
            .tab_ids_for_pane(dashboard_pane)
            .is_some_and(|tab_ids| tab_ids.contains(&dashboard_tab.id)
                && tab_ids.contains(&tab_id))
    );
}
