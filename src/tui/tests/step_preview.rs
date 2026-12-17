use super::*;
use crate::artifacts::{Difficulty, PlanClassification};

fn classification(rating: Difficulty) -> PlanClassification {
    PlanClassification::Classified {
        difficulty: rating,
        reason: "Several subsystems.\nTest recovery carefully.".into(),
    }
}

fn click_title(app: &mut TuiApp, area: Rect, label: &str) {
    let x = area.right() - 1 - label.chars().count() as u16;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, area.y));
}

#[test]
fn plan_preview_difficulty_title_and_copy_without_io() {
    for rating in [Difficulty::High, Difficulty::Medium, Difficulty::Low] {
        for archived in [false, true] {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            let (mut run, _) =
                single_artifact_recent_task(&root, "plan", "plan.md", "## My plan\n\nDo work.");
            run.metadata.step_executions[0].difficulty = Some(classification(rating));
            let card = TaskCardSelection::Recent(run.metadata.id);
            app.palette.error = Color::Rgb(212, 1, 2);
            app.palette.warning = Color::Rgb(213, 3, 4);
            app.palette.success = Color::Rgb(214, 5, 6);
            let expected = match rating {
                Difficulty::High => app.palette.error,
                Difficulty::Medium => app.palette.warning,
                Difficulty::Low => app.palette.success,
            };
            let scope = if archived {
                app.dashboard_max_age_hours = 1;
                app.dashboard_max_age_hours_config = Some(1);
                run.metadata.updated_at -= time::Duration::hours(24);
                app.open_core_tab(MainView::ArchivedTasks);
                app.icon_mode = IconMode::Ascii;
                TaskDetailHitScope::ArchivedTasks
            } else {
                app.open_core_tab(MainView::Dashboard);
                app.icon_mode = IconMode::Unicode;
                TaskDetailHitScope::Dashboard
            };
            app.recent_tasks = vec![run];
            click_step(&mut app, scope, card);
            let _guard = crate::tui::guarded_fs::forbid_io();
            for expanded in [false, true] {
                let arrow = match (archived, expanded) {
                    (true, true) => "v",
                    (true, false) => ">",
                    (false, true) => "▾",
                    (false, false) => "▸",
                };
                let label = format!("{arrow} Difficulty: {rating:?}");
                for _ in 0..2 {
                    let buffer = render_to_buffer(&mut app, 140, 44);
                    let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
                    let area = hit.dialog_area;
                    let x = area.right() - 1 - label.chars().count() as u16;
                    assert_eq!(buffer_row_text(&buffer, area.y, area.x + 1, 4), "Plan");
                    for (i, ch) in label.chars().enumerate() {
                        let cell = &buffer[(x + i as u16, area.y)];
                        let value = i >= "▸ Difficulty: ".chars().count();
                        assert_eq!(cell.symbol(), ch.to_string());
                        assert_eq!(cell.fg, if value { expected } else { app.palette.text });
                        assert_eq!(cell.modifier.contains(Modifier::BOLD), value);
                    }
                    let text = buffer_area_text(&buffer, hit.text_area);
                    assert_eq!(text.contains("Why this rating?"), expanded);
                    assert_eq!(text.contains("Several subsystems."), expanded);
                }
                app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
                app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                let copied = take_test_clipboard_text().unwrap();
                assert!(copied.contains("## My plan"));
                assert_eq!(
                    copied.contains("> Several subsystems.\n> Test recovery carefully."),
                    expanded
                );
                let area = app
                    .layout
                    .completion_result_body_hit
                    .as_ref()
                    .unwrap()
                    .dialog_area;
                click_title(&mut app, area, if expanded { "x" } else { &label });
                assert!(app.dialog_body_selection.is_none());
            }
            assert!(!render_to_text(&mut app, 130, 32).contains("Why this rating?"));
        }
    }
}

#[test]
fn plan_approval_difficulty_saves_passage_feedback_and_expanded_draft() {
    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    let plan = (1..=100)
        .map(|n| format!("- Passage {n:03} {}\n", "word ".repeat(8)))
        .collect::<String>();
    fs::write(step_artifact_path(&run, "plan"), &plan).unwrap();
    run.metadata.step_executions[0].difficulty = Some(classification(Difficulty::High));
    ArtifactStore::find_from(&root, run.metadata.id)
        .unwrap()
        .replace_metadata(&run.metadata)
        .unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    app.icon_mode = IconMode::Unicode;
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    let area = |app: &TuiApp| app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
    let guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 110, 24);
        assert!(text.contains("Plan Checkpoint 1-"));
        assert!(text.contains("▸ Difficulty: High"));
        assert!(!text.contains("Why this rating?"));
    }
    key(&mut app, KeyCode::PageDown);
    render_to_text(&mut app, 110, 24);
    let row = approval_body_scroll(&app);
    assert!(row > 0);
    let passage = format!("Passage {:03}", row + 1);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    drop(guard);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &tx,
        &logs,
    )
    .unwrap();
    let guard = crate::tui::guarded_fs::forbid_io();
    key(&mut app, KeyCode::Char('x'));
    render_to_text(&mut app, 110, 24);
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    assert!(app.dialog_body_selection.is_some());
    let popup = area(&app);
    click_title(&mut app, popup, "Difficulty: High");
    assert!(app.dialog_body_selection.is_none());
    for _ in 0..2 {
        let text = render_to_text(&mut app, 110, 24);
        assert!(text.contains("Why this rating?"));
        assert!(text.contains("▾ Difficulty: High"));
        assert_eq!(approval_body_scroll(&app), 0);
        assert_eq!(app.plan_approval_feedback.as_ref().unwrap().edit.text, "x");
    }
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.contains("Why this rating?"));
    assert!(copied.contains("> Several subsystems.\n> Test recovery carefully.\n\n- Passage 001"));
    assert!(copied.contains("Passage 100"));
    key(&mut app, KeyCode::PageDown);
    render_to_text(&mut app, 110, 24);
    let expanded_scroll = approval_body_scroll(&app);
    assert!(expanded_scroll > 0);
    drop(guard);

    // A failed refresh can show a placeholder at a different width for the same attempt.
    let path = step_artifact_path(&app.recent_tasks[0], "plan");
    fs::write(&path, [0xff]).unwrap();
    project_fixture_tasks(&mut app);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 70, 24);
        assert!(text.contains("Checkpoint artifact could not be loaded."));
        assert!(!text.contains("Difficulty: High"));
    }
    fs::write(&path, &plan).unwrap();
    project_fixture_tasks(&mut app);
    let guard = crate::tui::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 110, 24).contains("▾ Difficulty: High"));
    assert_eq!(approval_body_scroll(&app), expanded_scroll);
    assert_eq!(app.plan_approval_feedback.as_ref().unwrap().edit.text, "x");
    key(&mut app, KeyCode::Esc);
    drop(guard);
    let entry = app
        .palette_entries("Plan checkpoint")
        .into_iter()
        .find(|e| matches!(e.kind, PaletteEntryKind::PlanApproval { .. }))
        .unwrap();
    app.execute_palette_entry(entry, &tx);
    assert!(render_to_text(&mut app, 110, 24).contains("▾ Difficulty: High"));
    assert_eq!(approval_body_scroll(&app), expanded_scroll);
    render_to_text(&mut app, 52, 24);
    let popup = area(&app);
    click_title(&mut app, popup, "x");
    let buffer = render_to_buffer(&mut app, 52, 24);
    let hit = app.layout.approval_body_hit.as_ref().unwrap();
    let first = buffer_row_text(
        &buffer,
        hit.text_area.y,
        hit.text_area.x,
        hit.text_area.width,
    );
    assert!(first.contains(&passage), "{passage} vs {first}");
    assert!(hit.scroll > row);
    assert!(app.dialog_body_selection.is_none());
}

#[test]
fn plan_preview_difficulty_is_pinned_and_reopens_collapsed() {
    let (_temp, root) = temp_root();
    let (mut run, _) =
        single_artifact_recent_task(&root, "plan", "plan.md", &numbered_plan_lines(80));
    run.metadata.step_executions[0].difficulty = Some(classification(Difficulty::Low));
    let now = OffsetDateTime::now_utc();
    run.metadata.record_step_execution_start("plan", 2, now);
    run.metadata.step_executions[1].difficulty = Some(classification(Difficulty::High));
    let (mut app, tx, logs) = test_app_with_channels(root);
    let preview = || {
        CompletionResultDialog::for_step(&run, "plan", Some(&run.metadata.step_executions[0]), None)
    };
    app.show_step_preview(preview());
    let popup = |app: &TuiApp| {
        app.layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .dialog_area
    };
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    render_to_text(&mut app, 110, 28);
    key(&mut app, KeyCode::PageDown);
    let buffer = render_to_buffer(&mut app, 110, 28);
    let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
    let before = hit.scroll;
    assert!(before > 0);
    assert!(buffer_area_text(&buffer, popup(&app)).contains("Difficulty: Low"));
    let area = popup(&app);
    click_title(&mut app, area, "Low");
    assert!(render_to_text(&mut app, 110, 28).contains("Why this rating?"));
    let area = popup(&app);
    click_title(&mut app, area, "Low");
    render_to_text(&mut app, 110, 28);
    assert_eq!(
        app.layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .scroll,
        before
    );
    let area = popup(&app);
    click_title(&mut app, area, "Low");
    assert!(render_to_text(&mut app, 110, 28).contains("Why this rating?"));
    key(&mut app, KeyCode::Esc);
    app.show_step_preview(preview());
    assert!(!render_to_text(&mut app, 110, 28).contains("Why this rating?"));
    assert_eq!(
        app.layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .scroll,
        0
    );
}

#[test]
fn stopped_plan_approval_difficulty_matches_only_the_projected_attempt() {
    let (_temp, root) = temp_root();
    let mut run = queued_mutating_recent_task(
        &root,
        "checkpoint",
        OffsetDateTime::now_utc(),
        "test",
        "# First",
    );
    run.metadata.runtime_options = Some(TaskOptions::default());
    run.metadata.status = TaskStatus::Blocked;
    run.metadata.steps[0].attempts = 1;
    run.metadata.steps[0].status = StepStatus::Blocked;
    run.metadata.steps[0].error = Some("plan approval dismissed".into());
    run.metadata.step_executions[0].difficulty = Some(classification(Difficulty::Medium));
    ArtifactStore::find_from(&root, run.metadata.id)
        .unwrap()
        .replace_metadata(&run.metadata)
        .unwrap();
    let (mut app, tx, _) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.resume_selected_dashboard_task(&tx);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 140, 44);
            assert!(text.contains("Difficulty: Medium"), "{text}");
        }
        let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        click_title(&mut app, popup, "Medium");
        assert!(render_to_text(&mut app, 140, 44).contains("Why this rating?"));
    }
    let run = &mut app.recent_tasks[0];
    let now = OffsetDateTime::now_utc();
    run.metadata.record_step_execution_start("plan", 2, now);
    let execution = run.metadata.step_executions.last_mut().unwrap();
    execution.difficulty = Some(classification(Difficulty::Low));
    let dir = run.task_dir.join(&execution.execution_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plan.md"), "# Revised").unwrap();
    let artifact = format!("{}/plan.md", execution.execution_dir);
    run.metadata.steps[0].attempts = 2;
    project_fixture_tasks(&mut app);
    assert!(!render_to_text(&mut app, 140, 44).contains("Difficulty:"));
    app.recent_tasks[0].metadata.steps[0].artifact = Some(artifact);
    project_fixture_tasks(&mut app);
    let text = render_to_text(&mut app, 140, 44);
    assert!(
        text.contains("Difficulty: Low") && text.contains("Revised"),
        "{text}"
    );
    assert!(!text.contains("Why this rating?"));
    for unavailable in [
        None,
        Some(PlanClassification::Pending),
        Some(PlanClassification::Submitted),
        Some(PlanClassification::Skipped {
            warning: "unavailable".into(),
        }),
    ] {
        app.recent_tasks[0]
            .metadata
            .step_executions
            .last_mut()
            .unwrap()
            .difficulty = unavailable;
        project_fixture_tasks(&mut app);
        let text = render_to_text(&mut app, 140, 44);
        assert!(text.contains("Revised") && !text.contains("Difficulty:"));
    }
}

fn click_step(app: &mut TuiApp, scope: TaskDetailHitScope, card: TaskCardSelection) {
    render_to_text(app, 160, 44);
    let hit = main_hit_with_scope(
        app,
        scope,
        |kind| matches!(kind, MainContentHitKind::DashboardStepOutput { selection, step_index: 0 } if *selection == card),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(
        app.current_visible_modal_dialog(),
        Some(VisibleModalDialog::CompletionResult)
    );
}

#[test]
fn completed_formats_are_read_only_and_selectable() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Dashboard);
    for (id, result, expected) in [
        (
            "implement",
            json!({
                "summary": "Updated code", "validation_summary": "Checked",
                "changed_files": ["file.rs"], "patch_artifact": null,
                "file_line_stats": [{"path":"file.rs", "added":2, "deleted":3, "modified":4}]
            }),
            vec!["Updated code", "Checked", "file.rs", "-3", "+2", "~4"],
        ),
        (
            "tests",
            json!({
                "passed":false, "summary":"One failure", "commands":[
                    {"command":["cargo","check"],"status_code":0,"success":true},
                    {"command":["cargo","test"],"status_code":1,"success":false}
                ]
            }),
            vec![
                "Failed",
                "One failure",
                "Passed (exit 0)",
                "cargo check",
                "Failed (exit 1)",
                "cargo test",
            ],
        ),
        (
            "review",
            json!({"blockers":[
                {"impact":"low","issue":"typo"},
                {"impact":"high","issue":"data loss"},
                {"impact":"medium","issue":"missing test"}
            ]}),
            vec![
                "Review found blocking issues",
                "[HIGH] data loss",
                "[MEDIUM] missing test",
                "[LOW] typo",
            ],
        ),
        ("review", json!({"blockers":[]}), vec!["Review passed"]),
        (
            "git",
            json!({"subject":"Fix issue", "body":"Details\nSecond line"}),
            vec!["Fix issue", "Details", "Second line"],
        ),
        (
            "custom",
            json!({"count":42}),
            vec!["{", "  \"count\": 42", "}"],
        ),
    ] {
        let (run, _) = single_artifact_recent_task(&root, id, "output.json", &result.to_string());
        let selection = TaskCardSelection::Recent(run.metadata.id);
        app.recent_tasks = vec![run];
        app.open_dashboard_step_output(selection, 0);
        let text = render_to_text(&mut app, 120, 40);
        assert!(text.contains("[ View Artifacts ]"), "{text}");
        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        let copied = take_test_clipboard_text().unwrap();
        assert!(
            !copied.contains("[x]") && !copied.contains("[ ]"),
            "{copied}"
        );
        let mut rest = copied.as_str();
        for item in expected {
            rest = rest
                .split_once(item)
                .unwrap_or_else(|| panic!("missing {item} in {copied}"))
                .1;
        }
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    }
}

#[test]
fn archived_ask_preview_consumes_only_matching_notification_and_restores_draft() {
    let (_temp, root) = temp_root();
    let (other, _) = write_completed_ask_task(&root, "ask", "first", "# Other");
    let (id, _) = write_completed_ask_task(&root, "ask", "second", "# Requested");
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.dashboard_max_age_hours = 1;
    app.dashboard_max_age_hours_config = Some(1);
    app.recent_tasks
        .iter_mut()
        .find(|r| r.metadata.id == id)
        .unwrap()
        .metadata
        .updated_at -= time::Duration::hours(24);
    app.open_core_tab(MainView::ArchivedTasks);
    app.enqueue_completion_result_dialog_for_task(other);
    app.enqueue_completion_result_dialog_for_task(id);
    let stale = seed_modal_dismissal_composer_draft(&mut app, "draft");
    let card = TaskCardSelection::Recent(id);
    click_step(&mut app, TaskDetailHitScope::ArchivedTasks, card);
    let buffer = render_to_buffer(&mut app, 160, 44);
    let body = app.layout.completion_result_body_hit.as_ref().unwrap();
    let owner = main_hit_with_scope(
        &app,
        TaskDetailHitScope::ArchivedTasks,
        |kind| matches!(kind, MainContentHitKind::DashboardCard(selection) if *selection == card),
    );
    assert!(body.dialog_area.y >= owner.area.bottom());
    assert!(buffer_area_text(&buffer, body.content_area).contains("Requested"));
    assert_eq!(app.completion_result_dialogs.len(), 2);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert_composer_focus_restored_after_modal_dismissal(&app, "draft", stale);
    assert_eq!(app.completion_result_dialogs.len(), 1);
    assert_eq!(
        app.pending_completion_result_dialog().unwrap().task_id,
        other
    );
    assert!(!app.modal_dialogs_visible());
    app.open_core_tab(MainView::Dashboard);
    assert!(!app.modal_dialogs_visible());
    app.composer.prompt.clear();
    assert!(render_to_text(&mut app, 120, 30).contains("Other"));
}

#[test]
fn dashboard_preview_keeps_earlier_ask_execution_and_pending_confirmation() {
    let (_temp, root) = temp_root();
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", "# Original");
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_core_tab(MainView::Dashboard);
    app.enqueue_completion_result_dialog_for_task(id);
    let run = &mut app.recent_tasks[0];
    let now = OffsetDateTime::now_utc();
    let sequence = run.metadata.record_step_execution_start("ask", 2, now);
    run.metadata.complete_step_execution(sequence, now);
    fs::create_dir_all(dir.join("02-ask")).unwrap();
    fs::write(dir.join("02-ask/output.md"), "# Revised").unwrap();
    app.enqueue_completion_result_dialog_for_task(id);
    app.confirmation = Some((
        "Leave this queued?".into(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    app.composer.prompt = "unfinished".into();
    click_step(
        &mut app,
        TaskDetailHitScope::Dashboard,
        TaskCardSelection::Recent(id),
    );
    assert!(render_to_text(&mut app, 120, 30).contains("Revised"));
    assert_eq!(app.completion_result_dialogs.len(), 2);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(app.confirmation.is_some());
    assert!(!app.modal_dialogs_visible());
    assert_eq!(app.completion_result_dialogs.len(), 1);
    assert_eq!(
        app.pending_completion_result_dialog().unwrap().execution,
        Some(1)
    );
    assert_eq!(app.composer.prompt, "unfinished");
}

#[test]
fn active_plan_preview_pins_retry_and_reuses_browser() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "# First");
    run.metadata.status = TaskStatus::Running;
    let id = run.metadata.id;
    let retry = |run: &mut RecentTask, attempt, content| {
        let now = OffsetDateTime::now_utc();
        let sequence = run
            .metadata
            .record_step_execution_start("plan", attempt, now);
        run.metadata.complete_step_execution(sequence, now);
        let dir = run
            .task_dir
            .join(&run.metadata.step_executions.last().unwrap().execution_dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("plan.md"), content).unwrap();
    };
    retry(&mut run, 2, "# Second");
    let mut app = test_app(root);
    let (key, _) = seed_active_task_tab(&mut app, "preview");
    attach_active_task_tab_to_recent_task(&mut app, key, run);
    let browser = app.open_dashboard_task_output_tab(id).unwrap();
    app.open_core_tab(MainView::Dashboard);
    let tab = app.active_tab_id();
    click_step(
        &mut app,
        TaskDetailHitScope::Dashboard,
        TaskCardSelection::Active(key),
    );
    assert_eq!(app.active_tab_id(), tab);
    assert!(render_to_text(&mut app, 120, 32).contains("Second"));
    retry(&mut app.recent_tasks[0], 3, "# Third");
    app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.active_tab_id(), Some(browser));
    let state = app.task_output_state_for_tab(browser).unwrap();
    assert!(
        matches!(&state.entries[state.selected_output], TaskOutputEntry::File {path, ..} if path == "02-plan/plan.md")
    );
}

#[test]
fn grouped_card_previews_displayed_child_and_keeps_parent_selected() {
    let (_temp, root) = temp_root();
    let done = TaskStatus::Completed;
    let (parent, first, mut second) = dashboard_subtask_group_tasks(&root, done, done, done);
    let card = TaskCardSelection::Recent(parent.metadata.id);
    let child = second.metadata.id;
    record_test_step_executions(&mut second.metadata);
    let dir = second
        .task_dir
        .join(&second.metadata.step_executions[0].execution_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("output.md"), "# Child result").unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![parent, first, second];
    app.open_core_tab(MainView::Dashboard);
    click_step(&mut app, TaskDetailHitScope::Dashboard, card);
    assert!(render_to_text(&mut app, 140, 36).contains("Child result"));
    assert_eq!(app.selected_task_card, Some(card));
    assert_eq!(
        app.pending_completion_result_dialog().unwrap().task_id,
        child
    );
}

#[test]
fn narrow_preview_scrolls_and_keeps_both_buttons_inside_popup() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Dashboard);
    for content in ["{".as_bytes(), b"{}", b"", &[0xff]] {
        let (run, file) = single_artifact_recent_task(&root, "review", "output.json", "{}");
        fs::write(file, content).unwrap();
        let card = TaskCardSelection::Recent(run.metadata.id);
        app.recent_tasks = vec![run];
        app.open_dashboard_step_output(card, 0);
        let text = render_to_text(&mut app, 28, 12);
        assert!(text.contains("Result unavailable"), "{text}");
        assert!(
            text.contains("[ View Artifacts ]") && text.contains("[ Close ]"),
            "{text}"
        );
        let body = app.layout.completion_result_body_hit.as_ref().unwrap();
        for button in &app.layout.completion_result_button_hits {
            assert_eq!(button.area.intersection(body.dialog_area), button.area);
        }
        app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert!(app.pending_completion_result_dialog().unwrap().body_scroll > 0);
        let close = completion_result_button_hit(&app, CompletionResultDialogButton::Close);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            close.area.x,
            close.area.y,
        ));
        assert!(app.pending_completion_result_dialog().is_none());
    }
}

#[test]
fn difficulty_badge_and_dialog_use_cached_metadata() {
    for (rating, archived) in [Difficulty::Low, Difficulty::Medium, Difficulty::High]
        .into_iter()
        .flat_map(|rating| [(rating, false), (rating, true)])
    {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Edit");
        run.metadata.step_executions[0].difficulty = Some(PlanClassification::Classified {
            difficulty: rating,
            reason: "Verify the cache. Exercise restart.\n\n".repeat(60),
        });
        app.palette.success = Color::Rgb(1, 2, 3);
        app.palette.warning = Color::Rgb(4, 5, 6);
        app.palette.error = Color::Rgb(7, 8, 9);
        let scope = if archived {
            app.dashboard_max_age_hours = 1;
            app.dashboard_max_age_hours_config = Some(1);
            run.metadata.updated_at -= time::Duration::hours(24);
            app.open_core_tab(MainView::ArchivedTasks);
            TaskDetailHitScope::ArchivedTasks
        } else {
            app.open_core_tab(MainView::Dashboard);
            TaskDetailHitScope::Dashboard
        };
        app.recent_tasks = vec![run];
        let stale = seed_modal_dismissal_composer_draft(&mut app, "keep draft");
        let color = match rating {
            Difficulty::High => app.palette.error,
            Difficulty::Medium => app.palette.warning,
            Difficulty::Low => app.palette.success,
        };
        let expected = format!("Difficulty: {rating:?}");
        let _guard = crate::tui::guarded_fs::forbid_io();
        let assert_label = |buffer: &Buffer, x: u16, y: u16, prefix_color: Color| {
            for (i, ch) in expected.chars().enumerate() {
                let cell = &buffer[(x + i as u16, y)];
                let bold = i >= "Difficulty: ".len();
                assert_eq!(cell.symbol(), ch.to_string());
                assert_eq!(cell.fg, if bold { color } else { prefix_color });
                assert_eq!(cell.modifier.contains(Modifier::BOLD), bold);
            }
        };
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 160, 44);
            let area = main_hit_with_scope(&app, scope, |kind| {
                matches!(kind, MainContentHitKind::Difficulty(..))
            })
            .area;
            assert_eq!(usize::from(area.width), expected.len());
            assert_label(&buffer, area.x, area.y, app.palette.text);
        }
        let hit = main_hit_with_scope(&app, scope, |kind| {
            matches!(kind, MainContentHitKind::Difficulty(..))
        });
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        for scrolled in [false, true] {
            if scrolled {
                let end = KeyEvent::new(KeyCode::End, KeyModifiers::NONE);
                app.handle_completion_result_dialog_key(end);
            }
            let buffer = render_to_buffer(&mut app, 160, 44);
            assert!(buffer_to_text(&buffer).contains("Verify the cache"));
            let body = app.layout.completion_result_body_hit.as_ref().unwrap();
            let y = body.dialog_area.y;
            let scroll = app.pending_completion_result_dialog().unwrap().body_scroll;
            assert_eq!(scroll > 0, scrolled);
            let title = format!("{expected} {}-", scroll + 1);
            let (x, _) = text_position_in_row(&buffer, &title, y).unwrap();
            assert_label(&buffer, x, y, app.palette.border);
        }
        if archived {
            let close = app.layout.completion_result_button_hits[0].area;
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                close.x,
                close.y,
            ));
        } else {
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
        assert_composer_focus_restored_after_modal_dismissal(&app, "keep draft", stale);
        assert!(!app.modal_dialogs_visible());
    }
}

#[test]
fn difficulty_follows_displayed_child_and_hides_during_revision() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (parent, first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    let (plan, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Edit");
    second.metadata.steps = plan.metadata.steps;
    second.metadata.step_executions = plan.metadata.step_executions;
    second.metadata.step_executions[0].difficulty =
        Some(crate::artifacts::PlanClassification::Classified {
            difficulty: crate::artifacts::Difficulty::High,
            reason: "The plan changes persistence. Test rollback.".into(),
        });
    app.recent_tasks = vec![first, parent, second];
    assert!(render_to_text(&mut app, 160, 44).contains("Difficulty: High"));
    app.recent_tasks[2].metadata.steps[0].reset_for_retry();
    assert!(!render_to_text(&mut app, 160, 44).contains("Difficulty: High"));
}

#[test]
fn difficulty_price_includes_both_requests_across_revisions() {
    let audits = ["plan", "plan_difficulty", "plan", "plan_difficulty"]
        .into_iter()
        .enumerate()
        .map(|(i, id)| {
            let mut audit = dashboard_harness_invocation_audit(
                id,
                i as u32 + 1,
                HarnessInvocationStatus::Completed,
                "gpt-5.3-codex",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..Default::default()
                },
            );
            audit.attempt = (i / 2 + 1) as u32;
            audit.role =
                (id == "plan").then_some(crate::workflows::types::HarnessRole::WorkflowPlan);
            audit
        })
        .collect::<Vec<_>>();
    let cost = crate::tui::task_cost::estimate_harness_invocations_cost_result(
        &audits,
        crate::tui::PricingPeriod::at(OffsetDateTime::now_utc()),
    )
    .unwrap();
    assert_eq!(cost.amount_usd, 7.0);
}
