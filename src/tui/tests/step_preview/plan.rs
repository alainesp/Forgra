use super::*;

#[test]
fn plan_approval_models_edit_from_rating_without_io() {
    let (_temp, root) = temp_git_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    let mut steps = workflow_render_test_graph().steps().to_vec();
    steps[0] = plan_approval_test_graph().steps()[0].clone();
    steps[1].harness_role = Some(HarnessRole::WorkflowImplement);
    steps[2].harness_role = Some(HarnessRole::WorkflowReview);
    let mut replan = steps[0].clone();
    replan.id = "replan".into();
    replan.harness_role = Some(HarnessRole::Replan);
    replan.required_artifacts.push("plan".into());
    steps.insert(1, replan);
    run.metadata
        .steps
        .push(StepTaskMetadata::pending(&steps[2]));
    run.metadata
        .set_test_graph(WorkflowGraph::new(steps).unwrap());
    run.metadata.serial = true;
    let mut options = TaskOptions::serial();
    options.replan_minimum = crate::harness_config::RefactorMinimum::Low;
    run.metadata.runtime_options = Some(options);
    let plan = &mut run.metadata.step_executions[0];
    plan.difficulty = Some(subtasks_classification());
    for step in ["implement", "review"] {
        let mut s = recorded_request().selection;
        s.step = step.into();
        if step == "review" {
            s.harness = HarnessKind::Antigravity;
            s.model = None;
            s.effort = None;
        }
        plan.forecast.push(s);
    }
    let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"explicit-default","efforts":["low","high"],"default_effort":"high"},
        {"value":"no-default","efforts":["low","medium"]},
        {"value":"gpt-6.3-astra","efforts":["medium","high"]}
    ]}}}))
    .unwrap();
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(100)).unwrap();
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let frame = render_to_text(&mut app, 130, 46);
        assert!(frame.contains("Continue to Replan"), "{frame}");
        assert!(frame.contains("Original forecast"), "{frame}");
    }
    assert!(render_to_text(&mut app, 130, 46).contains("Subtasks (2)"));
    key(&mut app, KeyCode::Char('t'));
    key(&mut app, KeyCode::Enter);
    app.handle_paste("ignore").unwrap();
    assert!(render_to_text(&mut app, 130, 46).contains("Needs parser"));
    key(&mut app, KeyCode::Esc);
    for code in [KeyCode::Tab, KeyCode::Left, KeyCode::Enter] {
        key(&mut app, code);
    }
    app.handle_paste("Medium").unwrap();
    assert!(!render_to_text(&mut app, 130, 46).contains("No matches"));
    for code in [KeyCode::Esc, KeyCode::Left, KeyCode::Enter] {
        key(&mut app, code);
    }
    app.handle_paste("Carbon").unwrap();
    key(&mut app, KeyCode::Enter);
    let editor = &app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .editor;
    assert_eq!(editor.changes[0].selection.effort.as_deref(), Some("High"));
    assert!(!editor.changes[0].pinned);
    // Reset Review and wrap around to the Implement model.
    for code in [
        KeyCode::Right,
        KeyCode::Right,
        KeyCode::Enter,
        KeyCode::Left,
        KeyCode::Left,
        KeyCode::Enter,
    ] {
        key(&mut app, code);
    }
    app.handle_paste("unknown-model-foo").unwrap();
    key(&mut app, KeyCode::Enter);
    let frame = render_to_text(&mut app, 130, 46);
    assert!(frame.contains("No matches"), "{frame}");
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Enter);
    for c in "astra".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    let frame = render_to_text(&mut app, 130, 46);
    assert!(
        frame.contains("Selected models") && frame.contains("[Reset]"),
        "{frame}"
    );
    // Reveal a control in the middle of the stacked table and repaint it.
    render_to_text(&mut app, 42, 22);
    key(&mut app, KeyCode::Home);
    render_to_text(&mut app, 42, 22);
    key(&mut app, KeyCode::Left);
    for _ in 0..2 {
        let frame = render_to_text(&mut app, 42, 22);
        let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
        let hit = reading.hit.as_ref().unwrap();
        assert!(hit.scroll > 0 && hit.scroll < hit.max_scroll, "{frame}");
        assert!(
            reading.editor.hits.iter().any(|(_, c)| *c == (0, 1)),
            "{frame}"
        );
    }
    key(&mut app, KeyCode::Right);
    for (w, h) in [(42, 15), (42, 30), (130, 46)] {
        render_to_text(&mut app, w, h);
    }
    let editor = &app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .editor;
    assert_eq!(editor.changes.len(), 1);
    assert!(!editor.changes[0].pinned);
    assert_eq!(editor.changes[0].selection.effort.as_deref(), Some("high"));
    for (model, expected) in [("no-default", "low"), ("explicit-default", "low")] {
        key(&mut app, KeyCode::Enter);
        app.handle_paste(model).unwrap();
        key(&mut app, KeyCode::Enter);
        let editor = &app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor;
        assert_eq!(editor.changes[0].selection.model.as_deref(), Some(model));
        assert_eq!(
            editor.changes[0].selection.effort.as_deref(),
            Some(expected)
        );
    }
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Enter);
    app.handle_paste("low").unwrap();
    key(&mut app, KeyCode::Enter);
    render_to_text(&mut app, 130, 46);
    let editor = &app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .editor;
    assert!(editor.changes[0].pinned);
    assert_eq!(editor.changes[0].selection.effort.as_deref(), Some("low"));
    let hit = editor.hits.iter().find(|(_, c)| *c == (1, 1)).unwrap().0;
    for (kind, dx) in [
        (MouseEventKind::Down(MouseButton::Left), 0),
        (MouseEventKind::Drag(MouseButton::Left), 3),
        (MouseEventKind::Up(MouseButton::Left), 3),
    ] {
        app.handle_mouse_event(mouse(kind, hit.x + dx, hit.y));
    }
    assert!(app.dialog_body_selection.is_some());
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse_event(mouse(kind, hit.x, hit.y));
    }
    for c in "open".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    let frame = render_to_text(&mut app, 130, 46);
    assert!(frame.contains("OpenCode"), "{frame}");
    drop(_guard);
    key(&mut app, KeyCode::Esc);
    let entry = app
        .palette_entries("Plan checkpoint")
        .into_iter()
        .find(|e| matches!(e.kind, PaletteEntryKind::PlanApproval { .. }))
        .unwrap();
    app.execute_palette_entry(entry, &tx);
    let _guard = crate::tui::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 130, 46).contains("OpenCode"));
    for code in [
        KeyCode::Tab,
        KeyCode::Right,
        KeyCode::Right,
        KeyCode::Right,
        KeyCode::Enter,
    ] {
        key(&mut app, code);
    }
    let editor = &app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .editor;
    assert_eq!(editor.changes.len(), 1);
    assert_eq!(editor.changes[0].selection.step, "implement");
    key(&mut app, KeyCode::Left);
    key(&mut app, KeyCode::Enter);
    assert!(render_to_text(&mut app, 130, 46).contains("Original forecast"));
    key(&mut app, KeyCode::Enter);
    app.handle_paste("open").unwrap();
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Tab);
    drop(_guard);
    app.max_active_tasks = 0;
    let predecessor = uuid::Uuid::new_v4();
    let dir = app.recent_tasks[0].task_dir.clone();
    write_resume_manifest_with_serial_predecessors(&app.recent_tasks[0], [predecessor]);
    key(&mut app, KeyCode::Enter);
    let manifest = crate::launch_manifest::read_tui_launch_manifest(&dir).unwrap();
    assert_eq!(manifest.serial_predecessors(), &[predecessor]);
    let options = manifest.workflow_options().unwrap();
    assert_eq!(
        options
            .harness_override_for_step("implement")
            .map(|o| o.harness),
        Some(Some(HarnessKind::OpenCode)),
        "{:?}",
        app.error_message
    );
    assert!(options.is_serial());
    assert!(options.harness_override_for_step("review").is_none());
}

#[test]
fn markdown_plan_links_use_clicked_section_and_task_target() {
    let (_temp, root) = temp_git_root();
    let (mut run, _) =
        single_artifact_recent_task(&root, "plan", "plan.md", "[PlanFile](tracked.txt)");
    run.metadata.step_executions[0].difficulty = Some(PlanClassification::Skipped {
        warning: format!(
            "[RatingFile](tracked.txt) [Jump](#details)\n\n{}## Details",
            "more\n\n".repeat(15)
        ),
    });
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "plan",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    for label in ["RatingFile", "PlanFile", "Jump"] {
        let buffer = render_to_buffer(&mut app, 100, 30);
        let (x, y) = text_position(&buffer, label).unwrap();
        let mut event = mouse(MouseEventKind::Down(MouseButton::Left), x, y);
        event.modifiers = KeyModifiers::CONTROL;
        app.handle_mouse_event(event);
        if label == "Jump" {
            let text = render_to_text(&mut app, 100, 30);
            assert!(
                text.contains("Details") && text.contains("PlanFile"),
                "{text}"
            );
            continue;
        }
        let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
            panic!("{label} {:?}", app.error_message)
        };
        assert_eq!(
            tab.link_scope.as_ref().unwrap().0.task_id(),
            Some(run.metadata.id)
        );
        app.close_active_tab();
    }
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
fn stacked_plan_preview_right_click_copies_only_the_selected_body() {
    let (_temp, root) = temp_root();
    let (mut run, _) =
        single_artifact_recent_task(&root, "plan", "plan.md", "## My plan\n\nDo work.");
    run.metadata.step_executions[0].difficulty = Some(classification(Difficulty::High));
    let mut selection = recorded_request().selection;
    selection.step = "implement".into();
    run.metadata.step_executions[0].forecast.push(selection);
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "plan",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    render_to_text(&mut app, 44, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let _ = render_to_buffer(&mut app, 44, 24);
    let upper = app
        .pending_completion_result_dialog()
        .unwrap()
        .plan_reading
        .hit
        .clone()
        .expect("rating body");
    let lower = app
        .layout
        .completion_result_body_hit
        .clone()
        .expect("plan body");
    assert_ne!(upper.text_area, lower.text_area);
    assert!(upper.max_scroll > 0, "stacked forecast must overflow");

    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    let plan_selection = app.dialog_body_selection.clone().expect("plan selection");
    assert!(!matches!(
        plan_selection.target,
        DialogBodySelectionTarget::Rating(_)
    ));
    app.status_message = None;
    app.error_message = None;
    take_test_clipboard_text();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        upper.text_area.x,
        upper.text_area.y,
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    assert_eq!(app.dialog_body_selection, Some(plan_selection.clone()));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        lower.text_area.x,
        lower.text_area.y,
    ));
    let plan_copy = take_test_clipboard_text().expect("plan right-click copy");
    assert!(plan_copy.contains("## My plan"), "{plan_copy}");
    assert!(!plan_copy.contains("Several subsystems"), "{plan_copy}");
    assert_eq!(app.status_message.as_deref(), Some("copied dialog text"));
    assert_eq!(app.dialog_body_selection, Some(plan_selection));

    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(app.dialog_body_selection.is_none());
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    let rating_selection = app.dialog_body_selection.clone().expect("rating selection");
    assert!(matches!(
        rating_selection.target,
        DialogBodySelectionTarget::Rating(_)
    ));
    take_test_clipboard_text();
    app.status_message = None;
    app.error_message = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        lower.text_area.x,
        lower.text_area.y,
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        upper.text_area.x,
        upper.text_area.y,
    ));
    let rating_copy = take_test_clipboard_text().expect("rating right-click copy");
    assert!(rating_copy.contains("Several subsystems"), "{rating_copy}");
    assert!(rating_copy.contains("Original forecast"), "{rating_copy}");
    assert!(!rating_copy.contains("## My plan"), "{rating_copy}");
    assert_eq!(app.status_message.as_deref(), Some("copied dialog text"));

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    render_to_text(&mut app, 44, 24);
    let scrolled = app
        .pending_completion_result_dialog()
        .unwrap()
        .plan_reading
        .hit
        .as_ref()
        .unwrap()
        .scroll;
    assert!(scrolled > 0);
    let scrolled_selection = app.dialog_body_selection.clone();
    assert_eq!(
        scrolled_selection.as_ref().map(|s| &s.target),
        Some(&rating_selection.target)
    );
    assert_eq!(
        scrolled_selection.as_ref().map(|s| (s.anchor, s.focus)),
        Some((rating_selection.anchor, rating_selection.focus))
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        upper.text_area.x,
        upper.text_area.y,
    ));
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some(rating_copy.as_str())
    );
    assert_eq!(app.dialog_body_selection, scrolled_selection);
    assert_eq!(
        app.pending_completion_result_dialog()
            .unwrap()
            .plan_reading
            .hit
            .as_ref()
            .unwrap()
            .scroll,
        scrolled
    );
}

#[test]
fn history_notes_count_auxiliary_classifications_and_explains() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    let mut classifier = recorded_request();
    classifier.index = 2;
    classifier.evidence = None;
    classifier.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    let exec = &mut meta.step_executions[0];
    exec.requests = vec![recorded_request(), classifier];
    exec.transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::classification(2),
        status: TranscriptStatus::Failed,
    });
    for number in 1..=5 {
        let mut usage = crate::tui::explain::sample_usage(1, OffsetDateTime::now_utc());
        usage.model = Some("billing".into());
        usage.model_requested = number == 1;
        exec.transcripts.push(AuxiliaryTranscript {
            request: TranscriptRequest::Explain {
                number,
                request_id: usage.request_id,
            },
            status: if number == 1 {
                TranscriptStatus::Interrupted
            } else {
                TranscriptStatus::Completed
            },
        });
        meta.steps[0].explanation_usage.push(usage);
    }
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1\n\nExplain: 5")
    );
    let markdown = model_execution::history_markdown(meta);
    assert!(!markdown.contains("Notes"), "{markdown}");
    meta.step_executions[0].requests[1].status = HarnessInvocationStatus::Running;
    meta.step_executions[0].transcripts[0].status = TranscriptStatus::Interrupted;
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1\n\nExplain: 5")
    );
}

#[test]
fn classifier_repair_history_counts_one_classification() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    let mut first = recorded_request();
    first.index = 2;
    first.evidence = None;
    first.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    let mut repair = recorded_request();
    repair.index = 3;
    repair.evidence = None;
    repair.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    let exec = &mut meta.step_executions[0];
    exec.requests = vec![recorded_request(), first, repair];
    exec.transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::classification(2),
        status: TranscriptStatus::Failed,
    });
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1"),
        "{}",
        rows[0].settings[0].notes
    );
    assert_eq!(meta.step_executions[0].transcripts.len(), 1);
    meta.step_executions[0].transcripts[0].status = TranscriptStatus::Completed;
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1"),
        "{}",
        rows[0].settings[0].notes
    );
}

#[test]
fn replan_approval_toggles_saved_diff_without_io() {
    let (_temp, root) = temp_git_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let plan = plan_approval_test_graph().steps()[0].clone();
    let mut replan = plan.clone();
    replan.id = "replan".into();
    replan.harness_role = Some(HarnessRole::Replan);
    replan.required_artifacts.push("plan".into());
    let meta = &mut run.metadata;
    meta.set_test_graph(WorkflowGraph::new(vec![plan, replan.clone()]).unwrap());
    meta.steps[0].mark_completed(
        store
            .write_markdown_artifact("plan", "Old instructions")
            .unwrap(),
    );
    let mut pending = StepTaskMetadata::pending(&replan);
    pending.attempts = 1;
    pending.retry_state.original_plan = Some(1);
    pending.mark_waiting_for_user();
    meta.steps.push(pending);
    record_test_step_executions(meta);
    meta.step_executions[0].difficulty = Some(subtasks_classification());
    store.replace_metadata(meta).unwrap();
    store
        .write_markdown_artifact("replan", "New instructions")
        .unwrap();
    store
        .write_question(
            "replan",
            &json!({
                "task_id": meta.id, "step_id": "replan", "question": "",
                "presentation": {"kind":"plan_approval", "plan_step":"replan"},
                "output_schema": {}
            }),
        )
        .unwrap();
    run.metadata = store.read_metadata().unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    let click = |app: &mut TuiApp, x: u16, y: u16| {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    };
    for (w, h, expected, label) in [
        (160, 100, 144, "[V] Compare plan to replan"),
        (130, 46, 102, "[V] Compare plan to replan"),
        (42, 18, 42, "[V] Compare"),
    ] {
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, w, h);
            let text = buffer_to_text(&buffer);
            assert!(text.contains("Why this rating?"), "{text}");
            assert!(text.contains("New instructions"), "{text}");
            assert!(!text.contains("- Old instructions"), "{text}");
            let state = app.user_question_state.as_ref().expect("question state");
            assert!(state.plan_reading.expanded);
            assert!(!state.plan_reading.focus_rating);
            let button = state
                .plan_reading
                .compare_button
                .expect("expanded comparison action");
            let area = app
                .layout
                .approval_body_hit
                .as_ref()
                .expect("approval body")
                .dialog_area;
            assert_eq!(area.width, expected);
            assert_eq!(button.y, area.y);
            assert_eq!(
                button.right(),
                area.right() - 1,
                "right-aligned title action"
            );
            assert_eq!(
                buffer_row_text(&buffer, button.y, button.x, button.width),
                label
            );
            for x in button.x..button.right() {
                assert!(
                    buffer[(x, button.y)].modifier.contains(Modifier::BOLD),
                    "bold title action at {x}"
                );
            }
            assert!(!text.contains("[V] View replan"), "{text}");
        }
    }

    render_to_buffer(&mut app, 130, 46);
    press(&mut app, KeyCode::Char('d'));
    let buffer = render_to_buffer(&mut app, 130, 46);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Why this rating?"), "{text}");
    assert!(text.contains("Difficulty:"), "{text}");
    let state = app.user_question_state.as_mut().unwrap();
    assert!(!state.plan_reading.expanded);
    let button = state
        .plan_reading
        .compare_button
        .expect("centered comparison action");
    let area = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body")
        .dialog_area;
    let label = "[V] Compare plan to replan";
    assert_eq!(
        buffer_row_text(&buffer, button.y, button.x, button.width),
        label
    );
    assert_eq!(
        button.x,
        area.x + area.width / 2 - button.width / 2,
        "centered with difficulty"
    );
    let row = buffer_row_text(&buffer, area.y, area.x + 1, area.width - 2);
    assert!(row.contains("Replan Checkpoint"), "{row}");
    assert!(row.contains(label), "{row}");
    assert!(row.contains("Difficulty:"), "{row}");
    assert!(!state.plan_reading.show_changes);
    click(&mut app, button.x - 1, button.y);
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .show_changes
    );
    click(&mut app, button.right(), button.y);
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .show_changes
    );
    click(&mut app, button.x, button.y);
    let buffer = render_to_buffer(&mut app, 130, 46);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("- Old instructions"), "{text}");
    assert!(text.contains("+ New instructions"), "{text}");
    let state = app.user_question_state.as_ref().unwrap();
    assert!(state.plan_reading.show_changes);
    assert!(!state.plan_reading.expanded);
    let button = match state.plan_reading.compare_button {
        Some(button) => button,
        None => panic!(
            "no view replan action: {:?} area {:?}\n{text}",
            state.plan_reading,
            app.layout.approval_body_hit.as_ref().unwrap().dialog_area
        ),
    };
    assert_eq!(
        buffer_row_text(&buffer, button.y, button.x, button.width),
        "[V] View replan"
    );
    assert_eq!(
        button.x,
        area.x + area.width / 2 - button.width / 2,
        "centered comparison action"
    );
    app.dialog_body_selection = None;
    take_test_clipboard_text();
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let copied = take_test_clipboard_text().expect("replan comparison copy");
    assert!(copied.contains("- Old instructions"), "{copied}");
    assert!(copied.contains("+ New instructions"), "{copied}");
    assert!(!copied.contains("[V]"), "{copied}");
    assert!(!copied.contains(label), "{copied}");
    app.user_question_state
        .as_mut()
        .unwrap()
        .approval_body_scroll = 5;
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    assert!(app.dialog_body_selection.is_some());
    click(&mut app, button.right() - 1, button.y);
    let state = app.user_question_state.as_ref().unwrap();
    assert!(!state.plan_reading.show_changes);
    assert!(!state.plan_reading.expanded);
    assert!(!state.plan_reading.focus_rating);
    assert_eq!(state.approval_body_scroll, 0);
    assert!(app.dialog_body_selection.is_none());
    let text = render_to_text(&mut app, 130, 46);
    assert!(text.contains("New instructions") && !text.contains("- Old instructions"));
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .expanded
    );

    press(&mut app, KeyCode::Char('d'));
    render_to_text(&mut app, 130, 46);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .expanded
    );
    press(&mut app, KeyCode::Tab);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .focus_rating
    );
    press(&mut app, KeyCode::Char('V'));
    let text = render_to_text(&mut app, 130, 46);
    assert!(text.contains("- Old instructions"), "{text}");
    assert!(text.contains("Why this rating?"), "{text}");
    let state = app.user_question_state.as_ref().unwrap();
    assert!(state.plan_reading.show_changes);
    assert!(state.plan_reading.expanded);
    assert!(!state.plan_reading.focus_rating);
    assert!(app.dialog_body_selection.is_none());

    for (w, h, label) in [
        (130, 46, "[V] View replan"),
        (42, 18, "[V] View replan"),
        (32, 18, "[V] Replan"),
        (27, 18, "[V]"),
    ] {
        let buffer = render_to_buffer(&mut app, w, h);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("- Old instructions"), "{text}");
        let state = app.user_question_state.as_ref().unwrap();
        let button = state
            .plan_reading
            .compare_button
            .expect("narrow view replan");
        assert_eq!(
            buffer_row_text(&buffer, button.y, button.x, button.width),
            label
        );
        let area = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        assert_eq!(button.right(), area.right() - 1);
    }
    press(&mut app, KeyCode::Char('v'));
    let text = render_to_text(&mut app, 130, 46);
    assert!(text.contains("New instructions") && !text.contains("- Old instructions"));
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .show_changes
    );

    for (w, h, label) in [(130, 46, "Compare plan to replan"), (32, 18, "Compare")] {
        let _ = render_to_text(&mut app, w, h);
        let question = app.pending_user_question_dialog().expect("replan question");
        app.plan_approval_feedback = Some(PlanApprovalFeedback {
            original: question.clone(),
            key: question.key.clone(),
            edit: DialogTextEditState::new(),
        });
        render_to_text(&mut app, w, h);
        for ch in "keep V".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        assert!(app.plan_approval_feedback.is_some());
        assert!(
            !app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .show_changes
        );
        for code in [KeyCode::Left, KeyCode::Left] {
            press(&mut app, code);
        }
        let before = app.plan_approval_feedback.as_ref().unwrap().edit.clone();
        let buffer = render_to_buffer(&mut app, w, h);
        let state = app.user_question_state.as_ref().unwrap();
        let button = state.plan_reading.compare_button.expect("feedback action");
        assert_eq!(
            buffer_row_text(&buffer, button.y, button.x, button.width),
            label
        );
        let area = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        let row = buffer_row_text(&buffer, area.y, area.x + 1, area.width - 2);
        assert!(!row.contains("[V]"), "{row}");
        click(&mut app, button.x + button.width / 2, button.y);
        let after = app.plan_approval_feedback.as_ref().expect("feedback kept");
        assert_eq!(after.edit.text, before.text);
        assert_eq!(after.edit.cursor, before.cursor);
        assert!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .show_changes
        );
        let buffer = render_to_buffer(&mut app, w, h);
        let state = app.user_question_state.as_ref().unwrap();
        let button = state
            .plan_reading
            .compare_button
            .expect("feedback view replan");
        let view_label = if w == 130 { "View replan" } else { "Replan" };
        assert_eq!(
            buffer_row_text(&buffer, button.y, button.x, button.width),
            view_label
        );
        assert!(!view_label.contains("[V]"));
        let before_v = app
            .plan_approval_feedback
            .as_ref()
            .unwrap()
            .edit
            .text
            .clone();
        press(&mut app, KeyCode::Char('v'));
        assert!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .show_changes
        );
        let edited = &app.plan_approval_feedback.as_ref().unwrap().edit;
        assert_eq!(edited.text.len(), before_v.len() + 1);
        assert!(edited.text.contains('v'));
        click(&mut app, button.x, button.y);
        assert!(
            !app.user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .show_changes
        );
        assert!(app.plan_approval_feedback.is_some());
        app.plan_approval_feedback = None;
        app.user_question_state = None;
        app.saved_user_question_drafts.clear();
    }

    let text = render_to_text(&mut app, 60, 9);
    assert!(text.contains("New instructions"), "{text}");
    press(&mut app, KeyCode::Char('d'));
    let text = render_to_text(&mut app, 60, 9);
    assert!(text.contains("Why this rating?"), "{text}");
    assert!(!text.contains("[V]"), "{text}");
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .compare_button
            .is_none()
    );
    press(&mut app, KeyCode::Char('V'));
    let text = render_to_text(&mut app, 60, 9);
    assert!(text.contains("- Old instructions"), "{text}");
    let state = app.user_question_state.as_ref().unwrap();
    assert!(state.plan_reading.show_changes);
    assert!(!state.plan_reading.focus_rating);
    assert!(state.plan_reading.expanded);
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Why this rating?"), "{text}");
    assert!(text.contains("- Old instructions"), "{text}");
    let state = app.user_question_state.as_ref().unwrap();
    let button = state
        .plan_reading
        .compare_button
        .expect("comparison action");
    assert!(state.plan_reading.expanded);
    let area = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
    assert_eq!(
        buffer_row_text(
            &render_to_buffer(&mut app, 100, 30),
            button.y,
            button.x,
            button.width
        ),
        "[V] View replan"
    );
    assert_eq!(button.right(), area.right() - 1);
}

#[test]
fn replan_approval_without_saved_comparison_hides_action_without_io() {
    let (_temp, root) = temp_git_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let plan = plan_approval_test_graph().steps()[0].clone();
    let mut replan = plan.clone();
    replan.id = "replan".into();
    replan.harness_role = Some(HarnessRole::Replan);
    replan.required_artifacts.push("plan".into());
    let meta = &mut run.metadata;
    meta.set_test_graph(WorkflowGraph::new(vec![plan, replan.clone()]).unwrap());
    meta.steps[0].mark_completed(
        store
            .write_markdown_artifact("plan", "Old instructions")
            .unwrap(),
    );
    let mut pending = StepTaskMetadata::pending(&replan);
    pending.attempts = 1;
    pending.retry_state.original_plan = Some(1);
    pending.mark_waiting_for_user();
    meta.steps.push(pending);
    record_test_step_executions(meta);
    meta.step_executions[0].difficulty = Some(subtasks_classification());
    store.replace_metadata(meta).unwrap();
    store
        .write_markdown_artifact("replan", "New instructions")
        .unwrap();
    store
        .write_question(
            "replan",
            &json!({
                "task_id": meta.id, "step_id": "replan", "question": "",
                "presentation": {"kind":"plan_approval", "plan_step":"replan"},
                "output_schema": {}
            }),
        )
        .unwrap();
    run.metadata = store.read_metadata().unwrap();
    let plan_execution_dir = run
        .metadata
        .latest_step_execution("plan")
        .unwrap()
        .execution_dir
        .clone();
    fs::remove_file(run.task_dir.join(plan_execution_dir).join("plan.md")).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for (w, h) in [(130, 46), (42, 18)] {
        let text = render_to_text(&mut app, w, h);
        assert!(text.contains("New instructions"), "{text}");
        assert!(!text.contains("[V]"), "{text}");
        assert!(!text.contains("Compare plan"), "{text}");
        assert!(!text.contains("View replan"), "{text}");
        let state = app.user_question_state.as_ref().unwrap();
        assert!(state.plan_reading.compare_button.is_none());
        assert!(!state.plan_reading.show_changes);
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Char('V'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let text = render_to_text(&mut app, 130, 46);
    assert!(
        text.contains("New instructions") && !text.contains("- Old instructions"),
        "{text}"
    );
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .show_changes
    );
}

#[test]
fn refactor_plan_selector_cold_and_warm_without_io() {
    let (_temp, root) = temp_git_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    let mut steps = workflow_render_test_graph().steps().to_vec();
    steps[0] = plan_approval_test_graph().steps()[0].clone();
    steps[1].harness_role = Some(HarnessRole::WorkflowImplement);
    steps[2].harness_role = Some(HarnessRole::WorkflowReview);
    let mut refactor = steps[1].clone();
    refactor.id = "refactor".into();
    refactor.harness_role = Some(HarnessRole::Refactor);
    refactor.required_artifacts.push("implement".into());
    steps.push(refactor);
    run.metadata
        .set_test_graph(WorkflowGraph::new(steps).unwrap());
    run.metadata.serial = true;
    run.metadata.runtime_options = Some(TaskOptions::serial());
    let plan = &mut run.metadata.step_executions[0];
    plan.difficulty = Some(classification(Difficulty::High));
    for step in ["implement", "review"] {
        let mut s = recorded_request().selection;
        s.step = step.into();
        if step == "review" {
            s.harness = HarnessKind::Antigravity;
            s.model = None;
            s.effort = None;
        }
        plan.forecast.push(s);
    }
    let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":[
        {"value":"explicit-default","efforts":["low","high"],"default_effort":"high"},
        {"value":"no-default","efforts":["low","medium"]},
        {"value":"gpt-6.3-astra","efforts":["medium","high"]}
    ]}}}))
    .unwrap();
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(100)).unwrap();
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for mode in ["Auto", "Force", "Skip", "Auto"] {
        let frame = render_to_text(&mut app, 130, 46);
        assert!(frame.contains(&format!("Refactor [{mode}]")), "{frame}");
        key(&mut app, KeyCode::Char('f'));
    }
}

#[test]
fn subtasks_dismissal_cannot_reach_a_replacement_plan_preview() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "First plan");
    run.metadata.step_executions[0].difficulty = Some(subtasks_classification());
    run.metadata
        .record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
    let later = &mut run.metadata.step_executions[1];
    later.difficulty = Some(subtasks_classification());
    let dir = run.task_dir.join(&later.execution_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plan.md"), "Replacement plan").unwrap();
    let preview = |step: &str, index: usize| {
        CompletionResultDialog::for_step(
            &run,
            step,
            Some(&run.metadata.step_executions[index]),
            None,
        )
    };
    assert!(matches!(
        preview("replan", 0).result,
        CompletionResult::Unavailable(_)
    ));
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.show_step_preview(preview("plan", 0));
    render_to_text(&mut app, 100, 40);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    render_to_text(&mut app, 100, 40);
    assert!(app.subtasks.is_some());
    app.show_step_preview(preview("plan", 1));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(app.subtasks.is_none());
    assert!(render_to_text(&mut app, 100, 40).contains("Replacement plan"));
}

#[test]
fn difficulty_subtasks_preview_copies_source_without_io() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "## My plan");
    run.metadata.step_executions[0].difficulty = Some(subtasks_classification());
    run.metadata
        .record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
    let mut later = subtasks_classification();
    if let PlanClassification::Scored(a) = &mut later
        && let Some(crate::artifacts::Breakdown::Split { subtasks }) = &mut a.breakdown
    {
        subtasks[0].title = "Later title".into();
    }
    run.metadata.step_executions[1].difficulty = Some(later);
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "plan",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    reset_projection_load_counts();
    let _guard = crate::tui::guarded_fs::forbid_io();
    let frame = render_to_text(&mut app, 130, 46);
    assert!(frame.contains("Subtasks (2)"), "{frame}");
    let key = |app: &mut TuiApp, c| {
        app.handle_key(KeyEvent::new(c, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    let buffer = render_to_buffer(&mut app, 130, 46);
    let (x, y) = text_position(&buffer, "Subtasks (2)").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    for (w, h, layouts) in [(130, 46, 1), (130, 46, 1), (24, 9, 2), (130, 46, 3)] {
        let frame = render_to_text(&mut app, w, h);
        assert!(
            frame.contains("Subtasks") && !frame.contains("render failed"),
            "{frame}"
        );
        assert_eq!(app.subtasks.as_ref().unwrap().layouts, layouts);
        if w == 130 {
            assert!(frame.matches("Parse").count() >= 2, "{frame}");
            let buffer = render_to_buffer(&mut app, w, h);
            let (x, y) = text_position(&buffer, "Needs parser").unwrap();
            app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
            app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), x + 4, y));
            app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x + 4, y));
            app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Right), x, y));
            assert_eq!(take_test_clipboard_text().as_deref(), Some("Needs"));
        } else {
            app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 10, 4));
            assert_ne!(render_to_text(&mut app, w, h), frame);
            app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, 10, 4));
            assert_eq!(render_to_text(&mut app, w, h), frame);
        }
        for c in [
            KeyCode::Enter,
            KeyCode::Char('s'),
            KeyCode::End,
            KeyCode::Home,
        ] {
            key(&mut app, c);
        }
        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        let copy = take_test_clipboard_text().unwrap();
        assert!(!copy.contains("Later title"));
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Right), 10, 4));
        assert_eq!(take_test_clipboard_text().as_deref(), Some(copy.as_str()));
        assert!(
            copy.starts_with("```mermaid")
                && copy.contains("N1 --> N2")
                && copy.contains("Needs parser"),
            "{copy}"
        );
    }
    let buffer = render_to_buffer(&mut app, 130, 46);
    let (x, y) = text_position(&buffer, "[ Close ]").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(render_to_text(&mut app, 130, 46).contains("My plan"));
    assert_eq!(projection_load_count(), 0);
}

#[tokio::test]
async fn plan_subtasks_controls_render_without_io() {
    check_split_controls(false).await;
}

#[tokio::test]
async fn automatic_split_manual_controls_render_without_io() {
    check_split_controls(true).await;
}

async fn check_split_controls(disabled: bool) {
    let (_temp, root) = temp_git_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "plan",
        "Approve?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".into(),
        },
        OffsetDateTime::now_utc(),
    );
    run.metadata.step_executions[0].difficulty = Some(subtasks_classification());
    if disabled {
        run.metadata
            .runtime_options
            .get_or_insert_default()
            .subtasks_minimum = crate::harness_config::RefactorMinimum::Disabled;
    }
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(60)).unwrap();
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for width in [140, 130, 140] {
        let frame = render_to_text(&mut app, width, 46);
        assert!(
            frame.contains(if width == 130 {
                "Run subtasks"
            } else {
                "Run 2 subtasks"
            }),
            "{frame}"
        );
        app.handle_key(
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let child = render_to_text(&mut app, width, 46);
        assert!(
            child.contains("Run 2 subtasks") && child.contains("Needs parser"),
            "{child}"
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    }

    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    app.runtime_tx = Some(sender);
    for child in [false, true] {
        render_to_text(&mut app, 140, 46);
        if child {
            app.handle_key(
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            render_to_text(&mut app, 140, 46);
        }
        for _ in 0..2 {
            app.handle_key(
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        assert!(
            app.splitting.is_some(),
            "submission from child dialog = {child}"
        );
        // This rendering fixture has no frozen execution graph. The background
        // validator must reject it without replacing the displayed approval.
        let message = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match receiver.recv().await {
                    Some(msg @ TuiMessage::ModelImage(_)) => app.handle_tui_message(msg),
                    message => break message,
                }
            }
        })
        .await
        .unwrap();
        assert!(matches!(message, Some(TuiMessage::PlanSplit(_, Err(_)))));
        while let Ok(message) = receiver.try_recv() {
            assert!(matches!(message, TuiMessage::ModelImage(_)));
            app.handle_tui_message(message);
        }
        app.splitting = None;
    }
}
