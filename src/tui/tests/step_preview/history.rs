use super::*;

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
            vec!["[HIGH] data loss", "[MEDIUM] missing test", "[LOW] typo"],
        ),
        ("review", json!({"blockers":[]}), vec!["No findings."]),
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
fn execution_history_dialog_right_click_copies_scrolled_selection() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let (mut run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        &json!({
            "summary": "Current result",
            "validation_summary": "Checked",
            "changed_files": ["src/lib.rs"]
        })
        .to_string(),
    );
    let mut request = recorded_request();
    request.selection.step = "implement".into();
    request.selection.role = Some(HarnessRole::WorkflowImplement);
    run.metadata.step_executions[0].requests.push(request);
    let card = TaskCardSelection::Recent(run.metadata.id);
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    click_step(&mut app, TaskDetailHitScope::Dashboard, card);
    render_to_text(&mut app, 120, 30);
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    render_to_text(&mut app, 120, 30);
    let hit = app
        .layout
        .completion_result_body_hit
        .clone()
        .expect("execution history body");
    assert!(app.pending_completion_result_dialog().unwrap().body_scroll > 0);
    let selection_before = app.dialog_body_selection.clone();
    take_test_clipboard_text();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        hit.text_area.x,
        hit.text_area.bottom().saturating_sub(1),
    ));
    let copied = take_test_clipboard_text().expect("copied execution history");
    assert!(
        copied.starts_with(
            "| Step | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
        ),
        "{copied}"
    );
    assert!(copied.contains("Current result"), "{copied}");
    assert!(copied.contains("Changed files"), "{copied}");
    assert_eq!(app.status_message.as_deref(), Some("copied dialog text"));
    assert_eq!(app.error_message, None);
    assert_eq!(app.dialog_body_selection, selection_before);
}

#[test]
fn step_history_handles_missing_results_and_attempts() {
    for step in ["implement", "review"] {
        for recorded in [false, true] {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            let (mut run, _) = single_artifact_recent_task(&root, step, "output.json", "");
            if !recorded {
                run.metadata.step_executions.clear();
            }
            let card = TaskCardSelection::Recent(run.metadata.id);
            app.recent_tasks = vec![run];
            app.open_core_tab(MainView::Dashboard);
            click_step(&mut app, TaskDetailHitScope::Dashboard, card);
            let _guard = crate::tui::guarded_fs::forbid_io();
            render_to_text(&mut app, 120, 40);
            app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            let copied = take_test_clipboard_text().unwrap();
            if recorded {
                assert!(copied.starts_with(
                    "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
                ));
                assert_eq!(
                    copied.lines().nth(1).unwrap(),
                    "| --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- | --- |"
                );
                let row = copied.lines().nth(2).unwrap();
                let cells = row
                    .trim_matches('|')
                    .split(" | ")
                    .map(str::trim)
                    .collect::<Vec<_>>();
                assert_eq!(cells.len(), 10, "{copied}");
                assert!(cells[1..].iter().all(|cell| *cell == "—"), "{copied}");
                assert!(copied.contains(" |\n\nResult unavailable."));
            } else {
                assert!(copied.starts_with("Result unavailable."));
            }
        }
    }
}

#[test]
fn execution_history_attributes_triggers_only_to_numbered_rework() {
    use crate::artifacts::{ReviewEffortDecision, ReworkOrigin, ReworkTrigger};
    use crate::harness_config::ReviewReworkEffort;

    let triggers = [
        ReworkTrigger::Review,
        ReworkTrigger::Tests,
        ReworkTrigger::Checkpoint,
        ReworkTrigger::DeliveryTests,
        ReworkTrigger::GitTests,
    ];
    let implement_result = json!({
        "summary": "Latest",
        "validation_summary": "Checked",
        "changed_files": []
    })
    .to_string();
    let review_result = json!({"blockers": []}).to_string();

    for trigger in triggers {
        for (step, role, result) in [
            (
                "implement",
                HarnessRole::WorkflowImplement,
                &implement_result,
            ),
            ("review", HarnessRole::WorkflowReview, &review_result),
        ] {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            let (mut run, _) = single_artifact_recent_task(&root, step, "output.json", result);
            run.metadata.steps[0].retry_state.rework = Some(ReworkOrigin {
                trigger,
                execution: 7,
            });
            let mut request = recorded_request();
            request.selection.step = step.into();
            request.selection.role = Some(role);
            run.metadata.step_executions[0].requests.push(request);
            let rows = model_execution::history(&run.metadata, false);
            assert_eq!(rows.len(), 1);
            assert!(
                rows.iter()
                    .all(|row| row.settings.iter().all(|setting| setting.notes.is_empty()))
            );
            let markdown = model_execution::history_markdown(&run.metadata);
            assert!(!markdown.contains("| Notes |"), "{markdown}");
            assert!(!markdown.contains("(execution "), "{markdown}");
            if step == "implement" {
                let mut numbered = run.metadata.clone();
                numbered.steps[0].id = "rework-1".into();
                numbered.step_executions[0].step_id = "rework-1".into();
                let historical = model_execution::history_markdown(&numbered);
                assert!(historical.contains("| Notes |"), "{historical}");
                numbered.step_executions[0].retry_cause =
                    Some(crate::artifacts::RetryCause::Rework(trigger));
                assert_eq!(model_execution::history_markdown(&numbered), historical);
            }

            let card = TaskCardSelection::Recent(run.metadata.id);
            app.recent_tasks = vec![run];
            app.open_core_tab(MainView::Dashboard);
            click_step(&mut app, TaskDetailHitScope::Dashboard, card);
            let _guard = crate::tui::guarded_fs::forbid_io();
            let wide = render_to_text(&mut app, 300, 48);
            let header = wide
                .lines()
                .find(|line| line.contains("Cached") && line.contains("Provider"))
                .unwrap_or_else(|| panic!("history header: {wide}"));
            assert!(!header.contains("Notes"), "{wide}");
            assert!(!wide.contains("(execution "), "{wide}");
            app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            let copied = take_test_clipboard_text().unwrap();
            let (table, _) = copied.split_once("\n\n").unwrap();
            assert_eq!(table, markdown);
            assert!(!table.contains("| Notes |"), "{table}");

            let narrow = render_to_text(&mut app, 32, 32);
            assert!(!narrow.contains("Notes:"), "{narrow}");
            assert!(!narrow.contains("(execution "), "{narrow}");
            app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            let narrow_copy = take_test_clipboard_text().unwrap();
            assert_eq!(narrow_copy.split_once("\n\n").unwrap().0, markdown);
        }

        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        let (mut run, _) =
            single_artifact_recent_task(&root, "implement", "output.json", &implement_result);
        run.metadata.steps[0].retry_state.rework = Some(ReworkOrigin {
            trigger,
            execution: 7,
        });
        let now = OffsetDateTime::now_utc();
        let repair = ReviewEffortDecision {
            review_step: "review".into(),
            index: 1,
            mode: ReviewReworkEffort::Adaptive,
            harness: HarnessKind::Codex,
            model: Some("gpt-6.3-astra".into()),
            baseline: Some("low".into()),
            requested: Some("high".into()),
            manual: false,
            escalation_from: None,
            increased: true,
            reason: "Persistent High".into(),
            highs: Vec::new(),
        };
        let mut first = recorded_request();
        first.selection.step = "implement".into();
        first.selection.role = Some(HarnessRole::WorkflowImplement);
        first.selection.effort = Some("high".into());
        first.selection.fallback = Some("legacy fallback".into());
        first.selection.rework = Some(Box::new(repair.clone()));
        first.evidence.as_mut().unwrap().effort = Some("high".into());
        run.metadata.step_executions[0].requests.push(first);
        let owner = run
            .metadata
            .record_step_execution_start("implement", 2, now);
        let second_dir = run.metadata.step_executions[1].execution_dir.clone();
        let path = run.task_dir.join(&second_dir).join("output.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &implement_result).unwrap();
        let mut second = recorded_request();
        second.owner = owner;
        second.index = 2;
        second.selection.step = "implement".into();
        second.selection.role = Some(HarnessRole::WorkflowImplement);
        second.selection.effort = Some("low".into());
        second.selection.fallback = Some("legacy fallback".into());
        second.selection.rework = Some(Box::new(repair));
        second.evidence.as_mut().unwrap().effort = Some("low".into());
        run.metadata.step_executions[1].requests.push(second);
        let relative = format!("{second_dir}/output.json");
        run.metadata.step_executions[1]
            .artifact_paths
            .push(relative.clone());
        run.metadata.steps[0].artifact = Some(relative);
        run.metadata.step_executions[0].outcome = Some(StepStatus::Completed);
        run.metadata.step_executions[1].outcome = Some(StepStatus::Completed);

        let rows = model_execution::history(&run.metadata, false);
        assert_eq!(rows.len(), 2);
        for row in &rows {
            let notes = &row.settings[0].notes;
            assert!(
                notes.contains("Review repair (repeated High finding)"),
                "{notes}"
            );
            assert!(notes.contains("Fallback"), "{notes}");
            assert!(!notes.contains("(execution "), "{notes}");
        }
        assert!(
            rows[1].settings[0].notes.contains("effort"),
            "{:?}",
            rows[1]
        );
        let markdown = model_execution::history_markdown(&run.metadata);
        assert!(markdown.contains("| Notes |"), "{markdown}");
        assert!(
            markdown.contains("Review repair (repeated High finding)"),
            "{markdown}"
        );
        assert!(markdown.contains("Fallback"), "{markdown}");
        assert!(markdown.contains("effort"), "{markdown}");
        assert!(!markdown.contains("(execution "), "{markdown}");

        let card = TaskCardSelection::Recent(run.metadata.id);
        app.recent_tasks = vec![run];
        app.open_core_tab(MainView::Dashboard);
        click_step(&mut app, TaskDetailHitScope::Dashboard, card);
        let _guard = crate::tui::guarded_fs::forbid_io();
        let wide = render_to_text(&mut app, 300, 48);
        let header = wide
            .lines()
            .find(|line| line.contains("Cached") && line.contains("Provider"))
            .unwrap_or_else(|| panic!("history header: {wide}"));
        assert!(header.contains("Notes"), "{wide}");
        assert!(
            wide.contains("Review repair") && wide.contains("Fallback") && wide.contains("effort"),
            "{wide}"
        );
        assert!(!wide.contains("(execution "), "{wide}");
        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        let copied = take_test_clipboard_text().unwrap();
        assert_eq!(copied.split_once("\n\n").unwrap().0, markdown);

        let narrow = render_to_text(&mut app, 32, 32);
        assert!(narrow.contains("Notes:"), "{narrow}");
        assert!(
            narrow.contains("repair (repeated High finding)") && narrow.contains("Fallback"),
            "{narrow}"
        );
        assert!(!narrow.contains("(execution "), "{narrow}");
        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        let narrow_copy = take_test_clipboard_text().unwrap();
        assert_eq!(narrow_copy.split_once("\n\n").unwrap().0, markdown);
    }
}

#[test]
fn history_dialog_expands_to_smallest_useful_width_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let (mut run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        &json!({
            "summary": "Current result",
            "validation_summary": "Checked",
            "changed_files": ["src/lib.rs"]
        })
        .to_string(),
    );
    let mut request = recorded_request();
    request.selection.step = "implement".into();
    request.selection.role = Some(HarnessRole::WorkflowImplement);
    run.metadata.step_executions[0].requests.push(request);
    let execution = run.metadata.step_executions[0].clone();
    let owner = TaskCardDialogOwner {
        scope: TaskDetailHitScope::Dashboard,
        selection: TaskCardSelection::Recent(run.metadata.id),
    };
    let mut expanded =
        CompletionResultDialog::for_step(&run, "implement", Some(&execution), Some(owner));
    let row = model_execution::HistoryRow {
        sequence: 1,
        status: "WaitingForUser".into(),
        settings: vec![model_execution::HistoryCells {
            step: "Implement #12".into(),
            cost: "≈$0.12+".into(),
            tokens_in: "≈500.0k+".into(),
            tokens_out: "≈500.0k+".into(),
            cached: "≈500.0k+".into(),
            provider: "OpenCode".into(),
            model: "long-model-identif".into(),
            effort: "long-effort-13".into(),
            confirmed: "Pending".into(),
            notes: "wrapped notes".into(),
        }],
    };
    expanded.history = Some(std::sync::Arc::new(model_execution::StepHistory {
        rows: vec![row],
        markdown: "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed | Notes |"
            .into(),
    }));
    app.show_step_preview(expanded);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        for (height, expected) in [(120, 198), (120, 198), (40, 131), (40, 131)] {
            let buffer = render_to_buffer(&mut app, 220, height);
            let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
            assert_eq!(hit.dialog_area.width, expected);
            let text = buffer_area_text(&buffer, hit.text_area);
            assert!(text.starts_with("Step"), "{text}");
            for header in [
                "Status",
                "Cost",
                "In",
                "Out",
                "Cached",
                "Provider",
                "Model",
                "Effort",
                "Confirmed",
                "Notes",
            ] {
                assert!(text.contains(header), "missing {header}: {text}");
            }
            assert!(!text.contains("Provider/Model/Effort:"), "{text}");
            let lines = text.lines().collect::<Vec<_>>();
            let summary = lines
                .iter()
                .position(|line| line.trim() == "Summary")
                .expect("result after history");
            assert!(summary >= 2, "{text}");
            assert!(lines[summary - 1].trim().is_empty(), "{text}");
            assert!(!lines[summary - 2].trim().is_empty(), "{text}");
            assert_eq!(lines[summary + 1].trim(), "Current result");
            app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            let copied = take_test_clipboard_text().unwrap();
            assert!(copied.starts_with("| Step | Status | Cost |"), "{copied}");
            assert!(copied.contains("Current result"), "{copied}");
        }
    }
    let regular = CompletionResultDialog::for_step(&run, "implement", Some(&execution), None);
    app.show_step_preview(regular);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 220, 40);
    let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
    assert_eq!(hit.dialog_area.width, 116);
    let body = buffer_area_text(&buffer, hit.text_area);
    assert!(!body.starts_with("Step"), "{body}");
    assert!(body.contains("Current result"), "{body}");
}

#[test]
fn history_attempt_navigation_preserves_execution_on_retry() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let id = run.metadata.id;
    run.metadata.step_executions[0]
        .requests
        .push(recorded_request());
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(id);
    let tab = app.active_tab_id().unwrap();
    let press = |app: &mut TuiApp, key| {
        app.handle_task_output_key(tab, KeyEvent::new(key, KeyModifiers::NONE))
    };
    assert!(render_to_text(&mut app, 180, 60).contains("Original"));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Char(' '));
    assert!(!history_view(&app).expanded_folders.contains("history"));
    press(&mut app, KeyCode::Enter);
    let text = render_to_text(&mut app, 180, 60);
    assert!(text.contains("Plan") && !text.contains("Plan #1"), "{text}");
    assert!(text.contains("Confirmed"));
    press(&mut app, KeyCode::Right);
    assert_eq!(history_view(&app).history.unwrap().selected, 1);
    app.recent_tasks[0]
        .metadata
        .record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
    let text = render_to_text(&mut app, 180, 60);
    assert!(text.contains("Plan #1"), "{text}");
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for icons in [IconMode::Ascii, IconMode::Unicode] {
        app.icon_mode = icons;
        let text = render_to_text(&mut app, 180, 60);
        assert!(text.contains("Plan #1"));
        assert_eq!(text.matches("Plan #2").count(), 1, "{text}");
        let hit = main_hit(&app, |kind| {
            matches!(kind, MainContentHitKind::HistoryHeading(2))
        })
        .area;
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert_eq!(history_view(&app).history.unwrap().selected, 2);
        assert_eq!(history_view(&app).content_scroll, 0);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Char('c'));
        let copied = take_test_clipboard_text().unwrap();
        assert!(copied.contains("gpt-6.3-astra"));
        assert!(copied.contains("\n| Plan #2"));
        assert!(copied.starts_with(
            "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
        ));
        assert!(!copied.contains("Inherited from profile"));
        assert!(!copied.contains("Backend") && !copied.contains("Thread default"));
        let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
        assert!(copy.enabled);
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            copy.area.x,
            copy.area.y,
        ));
        assert_eq!(take_test_clipboard_text().unwrap(), copied);
    }
}

#[test]
fn history_attempt_live_fallback_keeps_transcript_default_and_accepts_clicks() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
    metadata.step_executions[0]
        .requests
        .push(recorded_request());
    let mut app = test_app(root.clone());
    let (_, tab_id) = seed_active_task_tab(&mut app, "test");
    let Some(MainTabKind::ActiveTask(active)) = active_tab_kind_mut(&mut app) else {
        panic!()
    };
    active.task_id = Some(metadata.id);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: root,
    }];
    let state = app.task_output_state_for_tab(tab_id).unwrap();
    assert!(matches!(
        state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { .. }
    ));
    render_to_text(&mut app, 150, 30);
    let row = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        row.area.x,
        row.area.y,
    ));
    assert!(render_to_text(&mut app, 150, 30).contains("Confirmed"));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab)) if tab.output.focus == TaskOutputFocus::Content
    ));
}

#[test]
fn history_attempt_compact_scroll_and_restart() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let id = run.metadata.id;
    for sequence in 1..=4 {
        if sequence > 1 {
            run.metadata
                .record_step_execution_start("plan", sequence, OffsetDateTime::now_utc());
        }
        let mut request = recorded_request();
        request.owner = sequence;
        request.evidence.as_mut().unwrap().model =
            Some("long-model-identifier-for-wrapped-heading".into());
        run.metadata
            .step_executions
            .last_mut()
            .unwrap()
            .requests
            .push(request);
    }
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run];
    app.open_task_tab(id);
    // Keep the history viewport compact even when the task tab defaults to collapsed.
    app.set_shared_composer_expanded(true);
    let tab = app.active_tab_id().unwrap();
    let press = |app: &mut TuiApp, key| {
        app.handle_task_output_key(tab, KeyEvent::new(key, KeyModifiers::NONE))
    };
    render_to_text(&mut app, 140, 26);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Enter);
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            render_to_text(&mut app, 35, 22);
            press(&mut app, KeyCode::Home);
            press(&mut app, KeyCode::Left);
            let text = render_to_text(&mut app, 35, 22);
            let headings = app
                .layout
                .main_content_hits
                .iter()
                .filter(|hit| matches!(hit.kind, MainContentHitKind::HistoryHeading(1)))
                .collect::<Vec<_>>();
            assert!(headings.len() > 1, "{text}");
            let area = headings[1].area;
            app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, area.x, area.y));
            assert!(history_view(&app).content_scroll > 0);
            press(&mut app, KeyCode::End);
            assert_eq!(history_view(&app).history.unwrap().selected, 4);
            press(&mut app, KeyCode::Right);
            assert_eq!(history_view(&app).history.unwrap().selected, 4);
            press(&mut app, KeyCode::Left);
            press(&mut app, KeyCode::Down);
            let pos = history_view(&app).history.unwrap();
            assert_eq!(pos.selected, 3);
            assert_eq!(pos.top, 3);
            render_to_text(&mut app, 48, 22);
            assert_eq!(history_view(&app).history.unwrap().top, 3);
            press(&mut app, KeyCode::PageDown);
            press(&mut app, KeyCode::PageUp);
        }
    }
    app.runtime_tx = None;
    let saved = capture_tui_state(&app);
    let expected = history_view(&app).history;
    for legacy in [None, Some(2), Some(99)] {
        let mut state: TuiState =
            serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        if let Some(sequence) = legacy {
            let saved_tab = state.tabs.iter_mut().find(|t| t.id == tab).unwrap();
            let WorkspaceTabKindState::Task {
                selected_output_key,
                expanded_output_steps,
                history,
                ..
            } = &mut saved_tab.kind
            else {
                panic!()
            };
            *history = None;
            *selected_output_key = Some(WorkspaceTaskOutputSelectionKey::Folder {
                key: format!("model:{sequence}"),
            });
            expanded_output_steps.insert("history".into());
        }
        let restored = restore_workspace_state(
            &state,
            &root,
            &root,
            &root,
            &app.recent_tasks,
            &[],
            Default::default(),
        );
        app.tabs = restored.tabs;
        render_to_text(&mut app, 48, 22);
        let output = history_view(&app);
        assert!(!output.expanded_folders.contains("history"));
        match legacy {
            None => assert_eq!(output.history, expected),
            Some(2) => assert_eq!(output.history.unwrap().selected, 2),
            _ => assert_eq!(output.content_scroll, 0),
        }
    }
}

#[test]
fn execution_selection_normalizes_automatic_and_separates_auxiliary_requests() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let mut request = recorded_request();
    request.selection.harness = HarnessKind::Antigravity;
    request.selection.model = None;
    request.selection.effort = None;
    request.selection.role = Some(HarnessRole::ImplementHigh);
    request.selection.plan = Some(1);
    request.selection.model = Some("gemini-4-neon-high".into());
    let evidence = request.evidence.as_mut().unwrap();
    evidence.provider = Some(HarnessKind::Antigravity);
    evidence.model = Some("Gemini 4 Neon (High)".into());
    evidence.effort = Some("High".into());
    assert_eq!(
        model_execution::compact(&request, false, IconMode::Unicode),
        "AGY / Neon / High"
    );
    run.metadata.step_executions[0]
        .requests
        .push(request.clone());
    let mut classifier = recorded_request();
    classifier.index = 2;
    classifier.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    run.metadata.step_executions[0].requests.push(classifier);
    let seq = run
        .metadata
        .record_step_execution_start("conflict", 1, OffsetDateTime::now_utc());
    request.index = 3;
    request.selection.role = Some(HarnessRole::ConflictResolution);
    request.evidence = None;
    run.metadata.step_executions[0].requests.push(request);
    run.metadata.step_executions[0]
        .transcript_routes
        .push((3, seq));
    run.metadata.step_executions[1].role = Some(HarnessRole::ConflictResolution);
    let plan = &run.metadata.step_executions[0];
    assert_eq!(model_execution::main(&run.metadata, plan).unwrap().index, 1);
    assert_eq!(
        model_execution::summary(&run.metadata, plan, IconMode::Unicode).unwrap(),
        "AGY / Neon / High"
    );
    let rows = model_execution::history(&run.metadata, false);
    assert_eq!(rows[0].settings.len(), 1);
    let details = model_execution::selection_details(&run.metadata, plan);
    assert!(details.contains("Classification: 1"));
    assert!(details.contains("Classification\nProvider:"), "{details}");
    assert_eq!(rows[1].settings[0].confirmed, "No");
    assert_eq!(
        model_execution::main(&run.metadata, &run.metadata.step_executions[1])
            .unwrap()
            .index,
        3
    );
    let mut app = test_app(root);
    let id = run.metadata.id;
    app.recent_tasks = vec![run];
    app.open_task_tab(id);
    let tab = app.active_tab_id().unwrap();
    app.activate_task_output_index(tab, 0);
    app.copy_selected_artifact_file(tab);
    let copied = take_test_clipboard_text().unwrap();
    assert!(!copied.contains("1 classification"));
    assert!(copied.contains("Conflict resolution"));
    assert!(!copied.contains("Conflict resolution #1"));
    assert!(!copied.contains("Model details"));
    let mut mixed = app.recent_tasks[0].metadata.clone();
    let plan = &mut mixed.step_executions[0];
    let mut repair = plan.requests[1].clone();
    repair.index = 4;
    repair.selection.role = Some(HarnessRole::WorkflowPlan);
    plan.requests.push(repair);
    let details = model_execution::selection_details(&mixed, &mixed.step_executions[0]);
    assert_eq!(details.matches("Classification\nProvider:").count(), 1);
    mixed.step_executions[0]
        .requests
        .last_mut()
        .unwrap()
        .selection
        .harness = HarnessKind::Muse;
    let details = model_execution::selection_details(&mixed, &mixed.step_executions[0]);
    assert_eq!(details.matches("Classification\nProvider:").count(), 2);
    assert!(details.contains("Classification\nProvider: Muse"));
}

#[test]
fn live_model_header_tracks_main_request_and_failure_history() {
    let (_temp, root) = temp_root();
    let (mut run, store) = active_transcript_recent_task(&root, &[("plan", StepStatus::Running)]);
    store.write_prompt("plan", "Plan prompt").unwrap();
    let mut main = recorded_request();
    main.status = HarnessInvocationStatus::Running;
    main.evidence = None;
    let mut classifier = recorded_request();
    classifier.index = 2;
    classifier.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    run.metadata.step_executions[0].requests = vec![main, classifier];
    let mut app = test_app(root);
    let (key, _) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, key, run);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = crate::tui::guarded_fs::forbid_io();
    render_to_text(&mut app, 140, 32);
    app.handle_tui_message(rx.blocking_recv().unwrap());
    for (status, expected) in [
        (HarnessInvocationStatus::Running, "Requested"),
        (HarnessInvocationStatus::Completed, "Unconfirmed"),
        (HarnessInvocationStatus::Failed, "Unconfirmed"),
    ] {
        let meta = &mut app.recent_tasks[0].metadata;
        meta.step_executions[0].requests[0].status = status;
        if status != HarnessInvocationStatus::Running {
            meta.status = TaskStatus::WaitingForUser;
            meta.step_mut("plan").unwrap().mark_waiting_for_user();
        }
        let text = render_to_text(&mut app, 140, 32);
        assert!(
            text.contains(&format!("Astra 6.3 / High · {expected}")),
            "{text}"
        );
    }
    let meta = &mut app.recent_tasks[0].metadata;
    let now = OffsetDateTime::now_utc();
    meta.update_step("plan", |s| {
        s.error = Some("failed".into());
        s.completed_at = Some(now);
    })
    .unwrap();
    assert_eq!(meta.step_executions[0].outcome, Some(StepStatus::Failed));
    meta.step_mut("plan").unwrap().mark_running(None);
    let owner = meta.record_step_execution_start("plan", 2, now);
    meta.step_executions[1]
        .requests
        .push(crate::artifacts::ModelRequest {
            owner,
            ..recorded_request()
        });
    meta.update_step("plan", |s| s.mark_completed("plan.md".into()))
        .unwrap();
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].status, "Failed");
    assert_eq!(rows[1].status, "Completed");
    meta.step_executions[0].outcome = Some(StepStatus::WaitingForUser);
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].status, "Failed");
}

#[test]
fn interactive_proposal_history_uses_classifier_model_and_tokens_without_io() {
    use crate::tui::task_cost::{AttemptUsage, TokenCount, UsageTokens};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let plan = &mut run.metadata.step_executions[0];
    plan.interactive_import = true;
    let mut classifier = recorded_request();
    classifier.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    plan.requests.push(classifier);
    let usage = AttemptUsage::from_cost(
        None,
        UsageTokens {
            input: TokenCount::recorded(42),
            output: TokenCount::recorded(8),
            cached: TokenCount::recorded(0),
        },
    );
    let usage = BTreeMap::from([(plan.sequence, usage)]);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let rows = model_execution::history_with_usage(&run.metadata, false, &usage);
        let cells = &rows[0].settings[0];
        assert!(cells.model.contains("Astra"));
        assert_eq!(cells.confirmed, "Yes");
        assert_eq!(cells.tokens_in, "42");
        assert_eq!(cells.tokens_out, "8");
        assert_eq!(cells.cached, "0");
    }
}

#[test]
fn all_completion_dialogs_omit_model_header_and_keep_selection_without_io() {
    let check = |app: &mut TuiApp,
                 expected_first: &str,
                 token: &str,
                 history_result: Option<&str>,
                 expected_buttons: usize,
                 expect_scroll: bool| {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let (width, height) = (64, 12);
        for _ in 0..2 {
            let buffer = render_to_buffer(app, width, height);
            let hit = app
                .layout
                .completion_result_body_hit
                .as_ref()
                .unwrap()
                .clone();
            assert_eq!(hit.text_area.y, hit.dialog_area.y + 2);
            assert_eq!(hit.content_area.y, hit.dialog_area.y + 2);
            let dialog = buffer_area_text(&buffer, hit.dialog_area);
            assert!(!dialog.contains("[M]"), "{dialog}");
            assert!(!dialog.contains("Model details"), "{dialog}");
            assert!(!dialog.contains("Codex / Astra 6.3 / Medium"), "{dialog}");
            assert!(!dialog.contains("Why this selection?"), "{dialog}");
            let body = buffer_area_text(&buffer, hit.text_area);
            let first = body.lines().next().unwrap_or_default();
            assert!(first.starts_with(expected_first), "{body}");
            assert!(body.starts_with(expected_first), "{body}");
            assert_eq!(
                app.layout.completion_result_button_hits.len(),
                expected_buttons
            );
            if history_result.is_some() {
                assert!(first.starts_with("Step"), "{body}");
            }
        }
        if let Some(result_text) = history_result {
            let buffer = render_to_buffer(app, width, 40);
            let hit = app
                .layout
                .completion_result_body_hit
                .as_ref()
                .unwrap()
                .clone();
            let body = buffer_area_text(&buffer, hit.text_area);
            let lines: Vec<_> = body.lines().collect();
            let index = lines
                .iter()
                .position(|line| line.contains(result_text))
                .unwrap_or_else(|| panic!("missing {result_text} in {body}"));
            assert!(lines[index - 1].trim().is_empty(), "{body}");
            assert!(!lines[index - 2].trim().is_empty(), "{body}");
        }
        app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        let buffer = render_to_buffer(app, width, height);
        let hit = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .clone();
        let scrolled = app.pending_completion_result_dialog().unwrap().body_scroll;
        if expect_scroll {
            assert!(scrolled > 0, "expected a scrollable completion dialog");
        }
        let scrolled_body = buffer_area_text(&buffer, hit.text_area);
        let dialog_before = buffer_area_text(&buffer, hit.dialog_area);
        app.handle_completion_result_dialog_key(ctrl_key('a'));
        app.handle_completion_result_dialog_key(ctrl_key('c'));
        let copied = take_test_clipboard_text().unwrap();
        for key in ['m', 'M'] {
            app.handle_completion_result_dialog_key(KeyEvent::new(
                KeyCode::Char(key),
                KeyModifiers::NONE,
            ));
            let buffer = render_to_buffer(app, width, height);
            let hit = app
                .layout
                .completion_result_body_hit
                .as_ref()
                .unwrap()
                .clone();
            assert_eq!(buffer_area_text(&buffer, hit.dialog_area), dialog_before);
            assert_eq!(buffer_area_text(&buffer, hit.text_area), scrolled_body);
            assert_eq!(
                app.pending_completion_result_dialog().unwrap().body_scroll,
                scrolled
            );
        }
        let hit = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .clone();
        let (x, y) = (hit.text_area.x, hit.text_area.y);
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, y));
        let buffer = render_to_buffer(app, width, height);
        let hit = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .clone();
        assert_eq!(buffer_area_text(&buffer, hit.dialog_area), dialog_before);
        assert_eq!(buffer_area_text(&buffer, hit.text_area), scrolled_body);
        assert_eq!(
            app.pending_completion_result_dialog().unwrap().body_scroll,
            scrolled
        );
        app.handle_completion_result_dialog_key(ctrl_key('a'));
        app.handle_completion_result_dialog_key(ctrl_key('c'));
        assert_eq!(take_test_clipboard_text().unwrap(), copied);
        app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        let buffer = render_to_buffer(app, width, height);
        let hit = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .clone();
        let (x, y) = (hit.text_area.y..hit.text_area.bottom())
            .find_map(|y| {
                let row = buffer_row_text(&buffer, y, hit.text_area.x, hit.text_area.width);
                let byte = row.find(token)?;
                let column = unicode_width::UnicodeWidthStr::width(&row[..byte]);
                Some((hit.text_area.x + column as u16, y))
            })
            .unwrap_or_else(|| panic!("missing token {token}"));
        let end_x = x + token.len() as u16;
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), end_x, y));
        app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, y));
        app.handle_completion_result_dialog_key(ctrl_key('c'));
        let selected = take_test_clipboard_text().expect("selected dialog text was not copied");
        assert!(selected.contains(token), "{selected}");
        let selection = app
            .dialog_body_selection
            .as_ref()
            .expect("body drag selection should remain active");
        assert!(selection.has_selection());
        assert!(!selection.dragging);
    };
    let long_lines = |first: &str| {
        let mut text = first.to_owned();
        for index in 2..=80 {
            text.push_str(&format!("\nline {index}"));
        }
        text
    };

    let (_temp, root) = temp_root();
    let answer = long_lines("Automatic result");
    let (id, _) = write_completed_ask_task(&root, "ask", "Question", &answer);
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let mut request = recorded_request();
    request.selection.step = "ask".into();
    request.selection.role = Some(HarnessRole::WorkflowAsk);
    metadata.step_executions[0].requests.push(request);
    store.replace_metadata(&metadata).unwrap();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Dashboard);
    app.enqueue_completion_result_dialog_for_task(id);
    show_dashboard_for_modal(&mut app);
    app.reveal_pending_modal_dialogs();
    render_to_text(&mut app, 120, 30);
    check(&mut app, "Automatic result", "Automatic", None, 3, true);

    let review_blockers = (1..=12)
        .map(|index| json!({"impact": "low", "issue": format!("Issue {index}")}))
        .collect::<Vec<_>>();
    let cases = [
        (
            "ask",
            "output.md",
            long_lines("Ask preview"),
            "Ask preview",
            "Ask",
            None,
        ),
        (
            "plan",
            "plan.md",
            long_lines("Plan result"),
            "Plan result",
            "Plan",
            None,
        ),
        (
            "git",
            "output.json",
            json!({"subject": "Git result", "body": long_lines("Detail")}).to_string(),
            "Git result",
            "Git",
            None,
        ),
        (
            "tests",
            "output.json",
            json!({"passed": true, "summary": long_lines("Tests result"), "commands": []})
                .to_string(),
            "Passed",
            "Passed",
            None,
        ),
        (
            "implement",
            "output.json",
            json!({
                "summary": long_lines("Implement result"),
                "validation_summary": "Checked",
                "changed_files": []
            })
            .to_string(),
            "Step",
            "Step",
            Some("Summary"),
        ),
        (
            "review",
            "output.json",
            json!({"blockers": review_blockers}).to_string(),
            "Step",
            "Step",
            Some("Issue 1"),
        ),
        (
            "custom",
            "output.json",
            json!({
                "count": 1,
                "items": (1..=20).map(|index| format!("item {index}")).collect::<Vec<_>>()
            })
            .to_string(),
            "{",
            "count",
            None,
        ),
        (
            "git",
            "output.md",
            String::new(),
            "Result unavailable",
            "Result",
            None,
        ),
    ];
    for (step, file, content, expected_first, token, history_result) in cases {
        let (_temp, root) = temp_root();
        let (mut run, _) = single_artifact_recent_task(&root, step, file, &content);
        let mut request = recorded_request();
        request.selection.step = step.into();
        run.metadata.step_executions[0].requests.push(request);
        let mut app = test_app(root);
        let card = TaskCardSelection::Recent(run.metadata.id);
        app.recent_tasks = vec![run];
        app.open_core_tab(MainView::Dashboard);
        click_step(&mut app, TaskDetailHitScope::Dashboard, card);
        check(
            &mut app,
            expected_first,
            token,
            history_result,
            2,
            !content.is_empty(),
        );
    }
}

#[test]
fn history_attempt_settings_evidence_and_markdown() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    run.metadata.status = TaskStatus::Running;
    let exec = &mut run.metadata.step_executions[0];
    exec.completed_at = None;
    let mut request = recorded_request();
    request.evidence.as_mut().unwrap().model = None;
    exec.requests.push(request.clone());
    request.index = 2;
    exec.requests.push(request.clone());
    request.index = 3;
    request.evidence.as_mut().unwrap().model_id = request.selection.model.clone();
    exec.requests.push(request.clone());
    request.index = 4;
    request.evidence.as_mut().unwrap().model_id = Some("gpt-5".into());
    request.evidence.as_mut().unwrap().effort = None;
    request.evidence.as_mut().unwrap().managed = true;
    exec.requests.push(request.clone());
    request.index = 5;
    request.evidence = None;
    request.selection.fallback = Some("a|b\n<c>".into());
    request.status = crate::artifacts::HarnessInvocationStatus::Running;
    exec.requests.push(request);
    let rows = model_execution::history(&run.metadata, false);
    let settings = &rows[0].settings;
    assert_eq!(settings.len(), 4);
    assert_eq!(settings[0].provider, "Codex");
    assert_eq!(settings[0].model, "Astra 6.3");
    assert_eq!(settings[0].effort, "High → Medium");
    assert_eq!(settings[0].confirmed, "No");
    assert_eq!(settings[1].provider, "Codex");
    assert_eq!(settings[1].model, "Astra 6.3");
    assert_eq!(settings[1].effort, "High → Medium");
    assert_eq!(settings[1].confirmed, "Yes");
    assert_eq!(settings[2].provider, "Codex");
    assert_eq!(settings[2].model, "Astra 6.3 → 5");
    assert_eq!(settings[2].effort, "Managed");
    assert_eq!(settings[2].confirmed, "Yes");
    assert_eq!(settings[3].provider, "Codex");
    assert_eq!(settings[3].model, "Astra 6.3");
    assert_eq!(settings[3].effort, "High (req)");
    assert_eq!(settings[3].confirmed, "Pending");
    let md = model_execution::history_markdown(&run.metadata);
    assert_eq!(md.lines().count(), 3);
    let lines = md.lines().collect::<Vec<_>>();
    assert_eq!(
        lines[0],
        "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed | Notes |"
    );
    assert_eq!(
        lines[1],
        "| --- | --- | ---: | ---: | ---: | ---: | --- | --- | --- | --- | --- |"
    );
    assert!(md.contains("| Codex<br>Codex<br>Codex<br>Codex |"), "{md}");
    assert!(
        md.contains("| gpt-6.3-astra<br>gpt-6.3-astra<br>gpt-6.3-astra → gpt-5<br>gpt-6.3-astra |"),
        "{md}"
    );
    assert!(
        md.contains("| High → Medium<br>High → Medium<br>Managed<br>High (req) |"),
        "{md}"
    );
    assert!(md.contains("No<br>Yes<br>Yes<br>Pending"));
    assert!(md.contains("<br>Fallback"));
    assert!(!md.contains("&lt;c&gt;"));
    assert!(!md.contains("thread-model") && !md.contains("openai"));
}

#[test]
fn opencode_go_models_shorten_in_summaries_and_history_while_markdown_keeps_full_ids() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let mut request = recorded_request();
    request.selection.harness = HarnessKind::OpenCode;
    request.selection.model = Some("opencode-go/gpt-6-luna".into());
    request.selection.effort = Some("high".into());
    request.evidence = Some(crate::artifacts::SelectionEvidence {
        provider: Some(HarnessKind::OpenCode),
        model: Some("opencode-go/gpt-6-luna".into()),
        model_id: Some("opencode-go/gpt-6-luna".into()),
        effort: Some("high".into()),
        ..Default::default()
    });
    assert_eq!(
        model_execution::compact(&request, false, IconMode::Unicode),
        "OpenCode / gpt-6-luna / High"
    );
    run.metadata.step_executions[0].requests.push(request);
    let rows = model_execution::history(&run.metadata, false);
    assert_eq!(rows[0].settings[0].provider, "OpenCode");
    assert_eq!(rows[0].settings[0].model, "gpt-6-luna");
    assert_eq!(rows[0].settings[0].effort, "High");
    let full = model_execution::history(&run.metadata, true);
    assert_eq!(full[0].settings[0].provider, "OpenCode");
    assert_eq!(full[0].settings[0].model, "opencode-go/gpt-6-luna");
    assert_eq!(full[0].settings[0].effort, "High");
    let md = model_execution::history_markdown(&run.metadata);
    assert!(md.contains("opencode-go/gpt-6-luna"), "{md}");
}

#[test]
fn missing_or_corrupt_attempt_audits_and_single_attempt_fallback() {
    use crate::artifacts::RequestUsageRecord;
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let now = OffsetDateTime::now_utc();
    let second = run.metadata.record_step_execution_start("plan", 2, now);
    run.metadata.steps[0].attempts = 2;
    let mut first_request = recorded_request();
    first_request.owner = 1;
    run.metadata.step_executions[0].requests.push(first_request);
    let mut second_request = recorded_request();
    second_request.owner = second;
    run.metadata.step_executions[1]
        .requests
        .push(second_request);
    let audit = dashboard_harness_invocation_audit(
        "plan",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        },
    );
    let first_path = crate::artifacts::task_execution_file_path(
        &run.task_dir,
        &run.metadata.step_executions[0].execution_dir,
        "harness-invocations.json",
    );
    let second_path = crate::artifacts::task_execution_file_path(
        &run.task_dir,
        &run.metadata.step_executions[1].execution_dir,
        "harness-invocations.json",
    );
    write_json(&first_path, &[audit]).unwrap();
    fs::create_dir_all(second_path.parent().unwrap()).unwrap();
    fs::write(&second_path, "{").unwrap();
    let id = run.metadata.id;
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    project_fixture_tasks(&mut app);
    let projection = &app.dashboard_task_projections[&id];
    assert!(projection.executions[&1].usage.cost.amount().is_some());
    assert!(projection.executions[&second].usage.unavailable);
    assert_eq!(projection.executions[&second].usage.cost_text(), "—");
    assert_eq!(
        projection.executions[&second]
            .usage
            .tokens
            .input
            .compact_text(),
        "—"
    );
    let rows =
        model_execution::history_with_usage(&run.metadata, false, &app.execution_usage_map(id));
    assert_ne!(rows[0].settings[0].cost, "—");
    assert_eq!(rows[1].settings[0].cost, "—");
    assert_eq!(rows[1].settings[0].tokens_in, "—");
    assert_eq!(rows[1].settings[0].tokens_out, "—");
    assert_eq!(rows[1].settings[0].cached, "—");

    let (_fallback_temp, fallback_root) = temp_root();
    let (mut fallback, _) =
        single_artifact_recent_task(&fallback_root, "plan", "plan.md", "Original");
    fallback.metadata.step_executions[0]
        .requests
        .push(recorded_request());
    let mut audit = dashboard_harness_invocation_audit(
        "plan",
        1,
        HarnessInvocationStatus::Completed,
        "Gemini 4 Neon",
        StepUsageMetrics {
            tokens_read: 40_000,
            ..Default::default()
        },
    );
    audit.harness = HarnessKind::Antigravity;
    audit.actual.as_mut().unwrap().provider = Some("antigravity".into());
    audit.request_usage = vec![RequestUsageRecord {
        provider: Some("antigravity".into()),
        model: Some("Gemini 4 Neon".into()),
        input_tokens: 40_000,
        output_tokens: 0,
        cache_write_input_tokens: Some(0),
        incomplete_reasons: vec!["request_boundaries_unknown".into()],
        ..Default::default()
    }];
    fallback.metadata.steps[0].usage = audit.usage;
    fallback.metadata.steps[0].request_usage = audit.request_usage.clone();
    fallback.metadata.steps[0].latest_harness_invocation = Some((&audit).into());
    let id = fallback.metadata.id;
    let mut app = test_app(fallback_root);
    app.recent_tasks = vec![fallback.clone()];
    project_fixture_tasks(&mut app);
    let usage = &app.dashboard_task_projections[&id].executions[&1].usage;
    assert!(!usage.unavailable);
    assert!(usage.cost_text().starts_with('~'), "{}", usage.cost_text());
    assert_eq!(usage.tokens.input.compact_text(), "40.0k");
    assert_eq!(usage.tokens.output.compact_text(), "0");
    assert_eq!(usage.tokens.cached.compact_text(), "0");
}

#[test]
fn projection_retains_retry_attempts_and_missing_audit_contributions() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let now = OffsetDateTime::now_utc();
    let second = run.metadata.record_step_execution_start("plan", 2, now);
    run.metadata.steps[0].attempts = 2;
    let usage = StepUsageMetrics {
        tokens_read: 1_000_000,
        ..Default::default()
    };
    let first_audit = dashboard_harness_invocation_audit(
        "plan",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        usage,
    );
    let second_audit = dashboard_harness_invocation_audit(
        "plan",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        usage,
    );
    let first_path = crate::artifacts::task_execution_file_path(
        &run.task_dir,
        &run.metadata.step_executions[0].execution_dir,
        "harness-invocations.json",
    );
    let second_path = crate::artifacts::task_execution_file_path(
        &run.task_dir,
        &run.metadata.step_executions[1].execution_dir,
        "harness-invocations.json",
    );
    write_json(&first_path, &std::slice::from_ref(&first_audit)).unwrap();
    fs::create_dir_all(second_path.parent().unwrap()).unwrap();
    let single = crate::tui::task_cost::estimate_harness_invocations_cost_result(
        &[first_audit],
        crate::tui::task_cost::PricingPeriod::current(),
    )
    .and_then(|result| result.amount())
    .unwrap();
    let id = run.metadata.id;
    let project = |run: &RecentTask| {
        let mut app = test_app(root.clone());
        app.recent_tasks = vec![run.clone()];
        project_fixture_tasks(&mut app);
        app.dashboard_task_projections[&id].clone()
    };

    // Both attempts recorded: the step total prices each attempt once.
    write_json(&second_path, &std::slice::from_ref(&second_audit)).unwrap();
    let projection = project(&run);
    assert!(
        (projection.cost.known_usd - 2.0 * single).abs() < 1e-9,
        "{:?}",
        projection.cost
    );
    assert_eq!(projection.cost.priceable_attempts, 2);
    assert_eq!(projection.cost.unpriceable_attempts, 0);

    // The second audit is corrupt but its invocation summary survives:
    // the attempt is still priced once and stays available in details.
    fs::write(&second_path, "{").unwrap();
    run.metadata.step_executions[1].invocation = Some(Box::new((&second_audit).into()));
    let projection = project(&run);
    assert!(
        (projection.cost.known_usd - 2.0 * single).abs() < 1e-9,
        "{:?}",
        projection.cost
    );
    assert_eq!(projection.cost.priceable_attempts, 2);
    let usage = &projection.executions[&second].usage;
    assert!(!usage.unavailable);
    assert_eq!(usage.cost.amount(), Some(single));

    // Neither audit nor summary: only the recorded attempt is priced,
    // and the missing attempt keeps the total's partial marker. Its
    // per-execution detail stays unavailable, as before.
    run.metadata.step_executions[1].invocation = None;
    let projection = project(&run);
    assert!(
        (projection.cost.known_usd - single).abs() < 1e-9,
        "{:?}",
        projection.cost
    );
    assert_eq!(projection.cost.priceable_attempts, 1);
    assert!(projection.cost.unpriceable_attempts >= 1);
    assert!(projection.executions[&second].usage.unavailable);
}

#[test]
fn opencode_go_label_collisions_keep_requested_confirmed_history_accurate() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let mut request = recorded_request();
    request.selection.harness = HarnessKind::OpenCode;
    request.selection.model = Some("glm-5.4".into());
    request.selection.effort = Some("high".into());
    request.evidence = Some(crate::artifacts::SelectionEvidence {
        provider: Some(HarnessKind::OpenCode),
        model: Some("opencode-go/glm-5.4".into()),
        model_id: Some("opencode-go/glm-5.4".into()),
        effort: Some("high".into()),
        ..Default::default()
    });
    assert_eq!(
        model_execution::compact(&request, false, IconMode::Unicode),
        "OpenCode / opencode-go/glm-5.4 ⚠ / High"
    );
    run.metadata.step_executions[0].requests.push(request);
    let rows = model_execution::history(&run.metadata, false);
    assert_eq!(rows[0].settings[0].provider, "OpenCode");
    assert_eq!(rows[0].settings[0].model, "glm-5.4 → opencode-go/glm-5.4");
    assert_eq!(rows[0].settings[0].effort, "High");
    let md = model_execution::history_markdown(&run.metadata);
    assert!(
        md.contains("| OpenCode | glm-5.4 → opencode-go/glm-5.4 | High |"),
        "{md}"
    );
}

#[test]
fn completed_history_omits_status_and_profile_while_keeping_context() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let (mut run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        &json!({"summary":"Done","validation_summary":"Checked","changed_files":[]}).to_string(),
    );
    run.metadata.status = TaskStatus::Completed;
    run.metadata.step_executions[0].outcome = Some(StepStatus::Completed);
    let mut request = recorded_request();
    request.selection.step = "implement".into();
    request.selection.role = Some(HarnessRole::ImplementHigh);
    request.selection.manual = true;
    request.selection.difficulty = Some(Difficulty::High);
    request.selection.fallback = Some("legacy fallback".into());
    request.selection.plan = Some(2);
    request.evidence.as_mut().unwrap().model_id = Some("gpt-6.3-astra".into());
    run.metadata.step_executions[0].requests.push(request);
    let card = TaskCardSelection::Recent(run.metadata.id);
    app.open_core_tab(MainView::Dashboard);
    app.recent_tasks = vec![run.clone()];
    click_step(&mut app, TaskDetailHitScope::Dashboard, card);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let frame = render_to_text(&mut app, 180, 50);
        let header = frame
            .lines()
            .find(|line| {
                line.contains("Provider") && line.contains("Model") && line.contains("Effort")
            })
            .unwrap();
        assert!(
            !header.contains("Status") && !header.contains("Profile"),
            "{frame}"
        );
        assert!(header.contains("Cached"), "{frame}");
        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        let copied = take_test_clipboard_text().unwrap();
        let (table, _) = copied.split_once("\n\n").unwrap();
        assert!(table.starts_with(
            "| Step | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed | Notes |"
        ));
        assert!(!table.contains("High profile") && !table.contains("| Profile |"));
        assert!(!table.contains("Manually selected"), "{table}");
        assert!(!table.contains("High difficulty"), "{table}");
        assert!(!table.contains("legacy fallback"), "{table}");
        assert!(
            !table.contains("Provider: Inherited from profile"),
            "{table}"
        );
        assert!(!table.contains("Plan execution 2"), "{table}");
        let narrow = render_to_text(&mut app, 32, 18);
        for label in ["Provider:", "Model:", "Effort:", "Confirmed:", "Notes:"] {
            assert!(narrow.contains(label), "missing {label}: {narrow}");
        }
        assert!(!narrow.contains("Provider/Model/Effort:"), "{narrow}");
        assert!(!narrow.contains("Tokens in/out/cached:"), "{narrow}");
        assert!(!narrow.contains("Profile:"), "{narrow}");
        assert!(!narrow.contains("High profile"), "{narrow}");
    }

    let id = run.metadata.id;
    let mut artifacts = test_app(root);
    artifacts.recent_tasks = vec![run];
    artifacts.open_task_tab(id);
    let tab = artifacts.active_tab_id().unwrap();
    artifacts.activate_task_output_index(tab, 0);
    render_to_text(&mut artifacts, 180, 50);
    let (tx, _rx) = mpsc::unbounded_channel();
    artifacts.runtime_tx = Some(tx);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let frame = render_to_text(&mut artifacts, 180, 50);
        let header = frame
            .lines()
            .find(|line| {
                line.contains("Provider") && line.contains("Model") && line.contains("Effort")
            })
            .unwrap();
        assert!(
            !header.contains("Status") && !header.contains("Profile"),
            "{frame}"
        );
        artifacts.copy_selected_artifact_file(tab);
        let copied = take_test_clipboard_text().unwrap();
        assert!(copied.starts_with(
            "| Step | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed | Notes |"
        ));
        assert!(!copied.contains("Manually selected"), "{copied}");
    }
}

#[test]
fn history_status_column_follows_attempt_outcomes_per_step_and_artifacts() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "implement", "output.json", "done");
    let now = OffsetDateTime::now_utc();
    run.metadata.step_executions[0].outcome = Some(StepStatus::Failed);
    let mut failed = recorded_request();
    failed.selection.step = "implement".into();
    failed.selection.role = Some(HarnessRole::WorkflowImplement);
    failed.status = HarnessInvocationStatus::Failed;
    run.metadata.step_executions[0].requests.push(failed);
    let second = run
        .metadata
        .record_step_execution_start("implement", 2, now);
    let mut completed = recorded_request();
    completed.owner = second;
    completed.selection.step = "implement".into();
    completed.selection.role = Some(HarnessRole::WorkflowImplement);
    run.metadata.step_executions[1].requests.push(completed);
    run.metadata.step_executions[1].outcome = Some(StepStatus::Completed);
    let history = model_execution::StepHistory::capture(&run.metadata, "implement").unwrap();
    assert_eq!(history.rows[0].status, "Failed");
    assert_eq!(history.rows[1].status, "Completed");
    assert!(history.markdown.starts_with(
        "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
    ));
    let id = run.metadata.id;
    let mut artifacts = test_app(root.clone());
    artifacts.recent_tasks = vec![run];
    artifacts.open_task_tab(id);
    let tab = artifacts.active_tab_id().unwrap();
    artifacts.activate_task_output_index(tab, 0);
    artifacts.copy_selected_artifact_file(tab);
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.starts_with(
        "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
    ));
    assert!(copied.contains("| Failed |"), "{copied}");
    assert!(copied.contains("| Completed |"), "{copied}");

    let (_review_temp, review_root) = temp_root();
    let (mut review, _) =
        single_artifact_recent_task(&review_root, "review", "output.json", "Review passed");
    review.metadata.step_executions[0].outcome = Some(StepStatus::Completed);
    let mut request = recorded_request();
    request.selection.step = "review".into();
    request.selection.role = Some(HarnessRole::WorkflowReview);
    review.metadata.step_executions[0].requests.push(request);
    let history = model_execution::StepHistory::capture(&review.metadata, "review").unwrap();
    assert_eq!(history.rows[0].status, "Completed");
    assert!(history.markdown.starts_with(
        "| Step | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
    ));
}

#[test]
fn history_token_cells_cover_normal_zero_incomplete_and_unavailable_attempts() {
    use crate::tui::task_cost::{AttemptUsage, TokenCount, UsageTokens};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let now = OffsetDateTime::now_utc();
    let mut sequences = vec![run.metadata.step_executions[0].sequence];
    for attempt in 2..=4 {
        sequences.push(
            run.metadata
                .record_step_execution_start("plan", attempt, now),
        );
    }
    for (index, sequence) in sequences.iter().copied().enumerate() {
        let execution = run
            .metadata
            .step_executions
            .iter_mut()
            .find(|execution| execution.sequence == sequence)
            .unwrap();
        let mut request = recorded_request();
        request.owner = sequence;
        request.selection.step = "plan".into();
        request.selection.role = Some(HarnessRole::WorkflowPlan);
        if index == 0 {
            let evidence = request.evidence.as_mut().unwrap();
            evidence.provider = Some(HarnessKind::Antigravity);
            evidence.model = None;
            evidence.effort = Some("medium".into());
        }
        execution.requests.push(request);
        execution.outcome = Some(StepStatus::Completed);
    }
    let mut usage = BTreeMap::new();
    usage.insert(
        sequences[0],
        AttemptUsage::from_cost(
            None,
            UsageTokens {
                input: TokenCount::recorded(1_200_000),
                output: TokenCount::recorded(25_120),
                cached: TokenCount::recorded(60),
            },
        ),
    );
    usage.insert(
        sequences[1],
        AttemptUsage::from_cost(
            None,
            UsageTokens {
                input: TokenCount::recorded(0),
                output: TokenCount::recorded(0),
                cached: TokenCount::recorded(0),
            },
        ),
    );
    usage.insert(
        sequences[2],
        AttemptUsage::from_cost(
            None,
            UsageTokens {
                input: TokenCount {
                    value: Some(1_000_000),
                    incomplete: true,
                    estimated: false,
                },
                output: TokenCount {
                    value: Some(500),
                    incomplete: true,
                    estimated: false,
                },
                cached: TokenCount::default(),
            },
        ),
    );
    usage.insert(
        sequences[3],
        AttemptUsage {
            unavailable: true,
            ..Default::default()
        },
    );
    let rows = model_execution::history_with_usage(&run.metadata, false, &usage);
    assert_eq!(rows[0].settings[0].tokens_in, "1.2M");
    assert_eq!(rows[0].settings[0].tokens_out, "25.1k");
    assert_eq!(rows[0].settings[0].cached, "60");
    assert_eq!(rows[0].settings[0].provider, "Codex → AGY");
    assert!(
        rows[0].settings[0]
            .model
            .to_ascii_lowercase()
            .contains("astra")
    );
    assert_eq!(rows[0].settings[0].effort, "High → Medium");
    assert_eq!(rows[1].settings[0].tokens_in, "0");
    assert_eq!(rows[1].settings[0].tokens_out, "0");
    assert_eq!(rows[1].settings[0].cached, "0");
    assert_eq!(rows[2].settings[0].tokens_in, "1.0M+");
    assert_eq!(rows[2].settings[0].tokens_out, "500+");
    assert_eq!(rows[2].settings[0].cached, "—");
    assert_eq!(rows[3].settings[0].tokens_in, "—");
    assert_eq!(rows[3].settings[0].tokens_out, "—");
    assert_eq!(rows[3].settings[0].cached, "—");
    assert_eq!(rows[3].settings[0].cost, "—");
    assert_eq!(rows.len(), 4);
    let history =
        model_execution::StepHistory::capture_with_usage(&run.metadata, "plan", &usage).unwrap();
    assert!(
        history.markdown.contains("| 1.2M | 25.1k | 60 |"),
        "{}",
        history.markdown
    );
    assert!(
        history.markdown.contains("| 1.0M+ | 500+ | — |"),
        "{}",
        history.markdown
    );
    assert!(
        history.markdown.contains("| — | — | — |"),
        "{}",
        history.markdown
    );
}

#[test]
fn verified_no_change_checkpoint_keeps_finish_label_after_stop_without_io() {
    for blocked in [false, true] {
        let (_temp, root) = temp_root();
        let mut run = implementation_checkpoint_task(&root, &[]);
        run.metadata.workflow_id = "plan_implement_review".into();
        run.metadata.set_test_graph(workflow_render_test_graph());
        let sequence = run
            .metadata
            .latest_step_execution("implement")
            .unwrap()
            .sequence;
        let step = run.metadata.step_mut("implement").unwrap();
        step.retry_state.no_change = Some(crate::artifacts::NoChange {
            sequence,
            head: "saved".into(),
            awaiting_approval: true,
        });
        if blocked {
            step.pending_question = None;
            step.mark_blocked("checkpoint blocked the workflow".into());
            run.metadata.set_status(TaskStatus::Blocked);
        }
        let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
        store.replace_metadata(&run.metadata).unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let selection = TaskCardSelection::Recent(run.metadata.id);
        app.selected_task_card = Some(selection);
        if blocked {
            click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
        }
        let _guard = crate::tui::guarded_fs::forbid_io();
        for width in [120, 96, 120] {
            let frame = render_to_text(&mut app, width, 36);
            assert!(frame.contains("Finish without patch"), "{frame}");
            assert!(!frame.contains("[ Continue ]"), "{frame}");
        }
    }
}

#[test]
fn execution_folder_selection_grouping_and_scroll_without_io() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let id = run.metadata.id;
    let mut request = recorded_request();
    request.selection.manual = true;
    request.selection.fallback = Some("Preferred model unavailable".into());
    request.evidence.as_mut().unwrap().fallback = request.selection.fallback.clone();
    for index in 1..=8 {
        request.index = index;
        if index > 2 {
            request.evidence.as_mut().unwrap().fallback = Some(format!(
                "Preferred effort unavailable for selection {index}"
            ));
        }
        run.metadata.step_executions[0]
            .requests
            .push(request.clone());
    }
    let details =
        model_execution::selection_details(&run.metadata, &run.metadata.step_executions[0]);
    assert_eq!(details.matches("Manually selected").count(), 7);
    assert!(details.contains("Preferred effort unavailable for selection 8"));
    let rows = model_execution::history(&run.metadata, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert_eq!(
        rows[0].settings[0].notes,
        "Model fallback · Effort fallback"
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(id);
    let tab = app.active_tab_id().unwrap();
    let first = first_execution_folder(&mut app, tab);
    app.activate_task_output_index(tab, first);
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for width in [100, 180] {
        render_to_text(&mut app, width, 24);
        app.scroll_task_output_content_by_id(tab, 1, 10000);
        let frame = render_to_text(&mut app, width, 24);
        assert!(history_view(&app).content_scroll > 0, "{frame}");
        assert!(frame.contains("Select a file"), "{frame}");
        assert!(!task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile).enabled);
    }
}

#[test]
fn history_changes_use_evidence_without_labelled_groups_on_final_setting() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    meta.step_executions[0].requests.push(recorded_request());
    let owner = meta.record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
    let mut request = recorded_request();
    request.owner = owner;
    meta.step_executions[1].requests.push(request.clone());
    request.index = 2;
    request.selection.effort = Some("low".into());
    let evidence = request.evidence.as_mut().unwrap();
    evidence.model_id = Some("gpt-5".into());
    evidence.effort = None;
    meta.step_executions[1].requests.push(request.clone());
    let rows = model_execution::history(meta, false);
    assert!(rows[1].settings[0].notes.is_empty());
    assert_eq!(rows[1].settings[1].notes, "model, effort ↓");
    request.evidence.as_mut().unwrap().effort = Some("high".into());
    meta.step_executions[1].requests[1] = request;
    assert_eq!(
        model_execution::history(meta, true)[1].settings[1].notes,
        "model, effort ↑"
    );
}

#[test]
fn history_change_notes_cover_tokens_order_merging_and_unchanged_settings() {
    let note =
        |prev: &crate::artifacts::ModelRequest, next: &crate::artifacts::ModelRequest| -> String {
            let (_temp, root) = temp_root();
            let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
            let meta = &mut run.metadata;
            let mut prev = prev.clone();
            prev.owner = meta.step_executions[0].sequence;
            meta.step_executions[0].requests.push(prev);
            let owner = meta.record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
            let mut next = next.clone();
            next.owner = owner;
            meta.step_executions[1].requests.push(next);
            let rows = model_execution::history(meta, false);
            rows[1].settings.last().unwrap().notes.clone()
        };
    let base = recorded_request();
    let mut same = base.clone();
    same.index = 2;
    assert_eq!(note(&base, &same), "");

    let mut provider = base.clone();
    provider.index = 2;
    provider.evidence.as_mut().unwrap().provider = Some(HarnessKind::Antigravity);
    assert_eq!(note(&base, &provider), "provider");

    let mut model = base.clone();
    model.index = 2;
    model.evidence.as_mut().unwrap().model_id = Some("gpt-5".into());
    assert_eq!(note(&base, &model), "model");

    let mut raised = base.clone();
    raised.index = 2;
    raised.selection.effort = Some("xhigh".into());
    raised.evidence.as_mut().unwrap().effort = Some("xhigh".into());
    let mut base_high = base.clone();
    base_high.evidence.as_mut().unwrap().effort = Some("high".into());
    assert_eq!(note(&base_high, &raised), "effort ↑");

    let mut lowered = base_high.clone();
    lowered.index = 2;
    lowered.selection.effort = Some("low".into());
    lowered.evidence.as_mut().unwrap().effort = Some("low".into());
    assert_eq!(note(&base_high, &lowered), "effort ↓");

    let mut directionless = base_high.clone();
    directionless.index = 2;
    directionless.selection.effort = Some("custom".into());
    directionless.evidence.as_mut().unwrap().effort = Some("custom".into());
    assert_eq!(note(&base_high, &directionless), "effort");

    let mut mixed = base.clone();
    mixed.index = 2;
    mixed.selection.model = Some("gpt-5".into());
    mixed.selection.effort = Some("low".into());
    let evidence = mixed.evidence.as_mut().unwrap();
    evidence.provider = Some(HarnessKind::Antigravity);
    evidence.model = None;
    evidence.model_id = None;
    evidence.effort = None;
    assert_eq!(note(&base, &mixed), "provider, model, effort ↓");

    assert_eq!(
        model_execution::ascii("model, effort ↑", IconMode::Ascii),
        "model, effort up"
    );
    assert_eq!(
        model_execution::ascii("provider, model, effort ↓", IconMode::Ascii),
        "provider, model, effort down"
    );
}

#[test]
fn history_change_note_wording_matches_across_artifacts_copy_and_markdown() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    let mut first = recorded_request();
    first.evidence.as_mut().unwrap().effort = Some("high".into());
    meta.step_executions[0].requests.push(first);
    let owner = meta.record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
    let mut second = recorded_request();
    second.owner = owner;
    second.index = 2;
    second.selection.effort = Some("low".into());
    second.evidence.as_mut().unwrap().effort = Some("low".into());
    meta.step_executions[1].requests.push(second);
    assert_eq!(
        model_execution::history(meta, false)[1].settings[0].notes,
        "effort ↓"
    );
    meta.step_executions[1].retry_cause = Some(crate::artifacts::RetryCause::Manual);
    let expected = "Manual retry · effort ↓";
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[1].settings[0].notes, expected);
    let exported = model_execution::history_markdown(meta);
    assert!(exported.contains(expected), "{exported}");
    assert!(
        !exported.contains("Changed:") && !exported.contains("Request changed:"),
        "{exported}"
    );
    let id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(id);
    let tab = app.active_tab_id().unwrap();
    app.activate_task_output_index(tab, 0);
    render_to_text(&mut app, 180, 50);
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let frame = render_to_text(&mut app, 180, 50);
    assert!(frame.contains(expected), "{frame}");
    let narrow = render_to_text(&mut app, 96, 50);
    assert!(narrow.contains("Manual retry"), "{narrow}");
    assert!(
        !frame.contains("Changed:") && !frame.contains("Request changed:"),
        "{frame}"
    );
    app.copy_selected_artifact_file(tab);
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.contains(expected), "{copied}");
    assert!(
        !copied.contains("Changed:") && !copied.contains("Request changed:"),
        "{copied}"
    );
}

#[test]
fn numbered_rework_uses_execution_order_artifact_folder_names() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.record_step_execution_start("plan", 1, now);
    metadata.record_step_execution_start("implement", 1, now);
    metadata.record_step_execution_start("review", 1, now);
    metadata.record_step_execution_start("rework-1", 1, now);
    metadata.record_step_execution_start("rework-1", 2, now);
    metadata.record_step_execution_start("rework-2", 1, now);
    for (id, execution) in [("rework-1", 3), ("rework-2", 5)] {
        let mut rework = StepTaskMetadata::pending(&workflow_render_test_graph().steps()[0]);
        rework.id = id.into();
        rework.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
            execution,
            trigger: crate::artifacts::ReworkTrigger::Review,
        });
        metadata.steps.push(rework);
    }
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    for execution in &metadata.step_executions {
        let dir = store.root().join(&execution.execution_dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("prompt.md"), "prompt").unwrap();
    }
    assert_eq!(
        metadata
            .step_executions
            .iter()
            .map(|execution| execution.execution_dir.as_str())
            .collect::<Vec<_>>(),
        [
            "01-plan",
            "02-implement",
            "03-review",
            "04-rework-1",
            "05-rework-1",
            "06-rework-2",
        ]
    );
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_owned(),
    };
    assert_eq!(run.metadata.active_implementation(), "rework-2");
    assert_eq!(
        task_output_folder_labels(&task_output_entries(&run, &BTreeSet::new())),
        [
            "Execution history",
            "01-plan",
            "02-implement",
            "03-review",
            "04-rework",
            "05-rework",
            "06-rework",
        ]
    );
}

#[test]
fn numbered_rework_keeps_conflict_resolution_in_its_own_artifact_folder() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.record_step_execution_start("rework-1", 1, now);
    metadata.record_artifact_execution_start(
        "rework-1_conflict_resolution",
        1,
        Some(HarnessRole::ConflictResolution),
        Some("rework-1-conflict-resolution".into()),
        Vec::new(),
        now,
    );
    metadata.record_step_execution_start("rework-1", 2, now);
    metadata.record_step_execution_start("rework-2", 1, now);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    for execution in &metadata.step_executions {
        let dir = store.root().join(&execution.execution_dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("prompt.md"), "prompt").unwrap();
    }
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_owned(),
    };
    assert_eq!(
        task_output_folder_labels(&task_output_entries(&run, &BTreeSet::new())),
        [
            "Execution history",
            "01-rework",
            "02-rework-1-conflict-resolution",
            "03-rework",
            "04-rework",
        ]
    );
}

#[test]
fn numbered_rework_folder_actions_resolve_the_original_execution_without_render_io() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.record_step_execution_start("plan", 1, now);
    metadata.record_step_execution_start("implement", 1, now);
    metadata.record_step_execution_start("review", 1, now);
    metadata.record_step_execution_start("rework-1", 1, now);
    metadata.record_step_execution_start("rework-1", 2, now);
    metadata.record_step_execution_start("rework-2", 1, now);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    for execution in &metadata.step_executions {
        let dir = store.root().join(&execution.execution_dir);
        fs::create_dir_all(&dir).unwrap();
        let sequence = execution.sequence;
        fs::write(dir.join("prompt.md"), format!("prompt-{sequence}")).unwrap();
        fs::write(dir.join("output.md"), format!("output-{sequence}")).unwrap();
    }
    let task_id = metadata.id;
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_owned(),
    };
    let expected_folder = canonical_file_manager_dir(&run.task_dir.join("04-rework-1")).unwrap();
    take_test_opened_artifacts_folder();

    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(task_id);
    let tab = app.active_tab_id().unwrap();
    let state = app.task_output_state_for_tab(tab).unwrap();
    assert_eq!(
        task_output_folder_labels(&state.entries),
        [
            "Execution history",
            "01-plan",
            "02-implement",
            "03-review",
            "04-rework",
            "05-rework",
            "06-rework",
        ]
    );
    let rework_index = state
        .entries
        .iter()
        .position(|entry| {
            matches!(
                entry,
                TaskOutputEntry::Folder { key, label, .. }
                    if key == "exec:4" && label == "04-rework"
            )
        })
        .unwrap();
    app.activate_task_output_index(tab, rework_index);
    let state = app.task_output_state_for_tab(tab).unwrap();
    assert!(state.expanded_steps.contains("exec:4"));
    assert!(matches!(
        &state.entries[state.selected_output],
        TaskOutputEntry::Folder { key, label, .. }
            if key == "exec:4" && label == "04-rework"
    ));
    let files = task_output_file_labels_and_paths(&state.entries);
    assert!(files.contains(&("prompt.md".to_owned(), "04-rework-1/prompt.md".to_owned())));
    assert!(files.contains(&("output.md".to_owned(), "04-rework-1/output.md".to_owned())));

    app.open_task_artifacts_folder(tab);
    assert_eq!(take_test_opened_artifacts_folder(), Some(expected_folder));
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
    let folder_text = render_to_text(&mut app, 160, 36);
    assert!(folder_text.contains("04-rework"), "{folder_text}");
    assert!(
        folder_text.contains("Select a file under 04-rework."),
        "{folder_text}"
    );

    let file_index = state
        .entries
        .iter()
        .position(|entry| {
            matches!(entry, TaskOutputEntry::File { path, .. } if path == "04-rework-1/output.md")
        })
        .unwrap();
    app.activate_task_output_index(tab, file_index);
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("Rework #1/output.md"), "{text}");
    assert!(text.contains("output-4"), "{text}");

    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab = app.active_tab_id().unwrap();
    let state = app.task_output_state_for_tab(tab).unwrap();
    let rework_index = state
        .entries
        .iter()
        .position(|entry| matches!(entry, TaskOutputEntry::Folder { key, .. } if key == "exec:4"))
        .unwrap();
    app.activate_task_output_index(tab, rework_index);
    let (collection_tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(collection_tx);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 160, 36);
        assert!(text.contains("04-rework"), "{text}");
        assert!(text.contains("Select a file under 04-rework."), "{text}");
    }
}
