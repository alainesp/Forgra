use super::*;

#[test]
fn plan_preview_difficulty_title_and_copy_without_io() {
    for rating in [
        Difficulty::XHigh,
        Difficulty::High,
        Difficulty::Medium,
        Difficulty::Low,
    ] {
        for archived in [false, true] {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            let (mut run, _) =
                single_artifact_recent_task(&root, "plan", "plan.md", "## My plan\n\nDo work.");
            run.metadata.step_executions[0].difficulty = Some(if rating == Difficulty::XHigh {
                crate::artifacts::Assessment::parse(&serde_json::json!({
                    "difficulty":9,"architectural_interactions":3,"implementation_complexity":2,"defect_risk":2,"verification_difficulty":1,
                    "material_risks":["durable_execution_recovery"],"reason":"Several subsystems. Test recovery carefully."
                })).unwrap()
            } else {
                classification(rating)
            });
            let execution = &mut run.metadata.step_executions[0];
            if let Some(PlanClassification::Scored(score)) = &mut execution.difficulty {
                let PlanClassification::Scored(example) = subtasks_classification() else {
                    panic!()
                };
                score.breakdown = example.breakdown;
            }
            execution.requests.push(recorded_request());
            let mut selection = recorded_request().selection;
            selection.step = "implement".into();
            selection.role = Some(HarnessRole::ImplementMedium);
            selection.fallback = Some("Hidden explanation".into());
            execution.forecast.push(selection);
            let card = TaskCardSelection::Recent(run.metadata.id);
            app.palette.error = Color::Rgb(212, 1, 2);
            app.palette.warning = Color::Rgb(213, 3, 4);
            app.palette.success = Color::Rgb(214, 5, 6);
            let expected = match rating {
                Difficulty::High | Difficulty::XHigh => app.palette.error,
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
                let label = if rating == Difficulty::XHigh {
                    format!(
                        "{arrow} Difficulty: 9/10 {} xHigh",
                        if archived { "-" } else { "·" }
                    )
                } else {
                    format!("{arrow} Difficulty: {rating:?}")
                };
                for _ in 0..2 {
                    let buffer = render_to_buffer(&mut app, 140, 44);
                    let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
                    let upper = app
                        .pending_completion_result_dialog()
                        .unwrap()
                        .plan_reading
                        .hit
                        .as_ref();
                    let area = upper.map_or(hit.dialog_area, |h| h.dialog_area);
                    let x = area.right() - 1 - label.chars().count() as u16;
                    assert_eq!(
                        buffer_row_text(&buffer, hit.dialog_area.y, area.x + 1, 4),
                        "Plan"
                    );
                    for (i, ch) in label.chars().enumerate() {
                        let cell = &buffer[(x + i as u16, area.y)];
                        let value = i >= "▸ Difficulty: ".chars().count();
                        let is_x = rating == Difficulty::XHigh
                            && value
                            && i == label.chars().count() - "xHigh".len();
                        assert_eq!(cell.symbol(), ch.to_string());
                        assert_eq!(
                            cell.fg,
                            if !value {
                                app.palette.text
                            } else if is_x {
                                app.palette.accent
                            } else {
                                expected
                            }
                        );
                        assert_eq!(cell.modifier.contains(Modifier::BOLD), value);
                        assert_eq!(
                            cell.modifier.contains(Modifier::UNDERLINED),
                            rating == Difficulty::XHigh && value
                        );
                    }
                    let text = buffer_area_text(&buffer, area);
                    assert_eq!(text.contains("Subtasks (2)"), rating == Difficulty::XHigh);
                    assert_eq!(text.contains("Why this rating?"), expanded);
                    assert_eq!(text.contains("Several subsystems."), expanded);
                }
                if rating == Difficulty::XHigh {
                    for code in [KeyCode::Char('t'), KeyCode::Esc] {
                        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                            .unwrap();
                        let frame = render_to_text(&mut app, 140, 44);
                        assert_eq!(frame.contains("Needs parser"), code != KeyCode::Esc);
                    }
                }
                if expanded {
                    app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx, &logs)
                        .unwrap();
                    for width in [48, 140] {
                        render_to_text(&mut app, width, 44);
                        app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx, &logs)
                            .unwrap();
                        let buffer = render_to_buffer(&mut app, width, 44);
                        assert_forecast(&buffer, app.palette.text, width == 48);
                        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
                        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                        let copy = take_test_clipboard_text().unwrap();
                        app.clear_dialog_body_selection();
                        assert!(copy.contains(FORECAST_MARKDOWN), "{copy}");
                        if rating == Difficulty::XHigh {
                            assert!(
                                copy.contains("Architectural interactions 3/3")
                                    && copy.contains("durable execution recovery"),
                                "{copy}"
                            );
                        }
                        assert!(!copy.contains("Hidden explanation") && !copy.contains("My plan"));
                    }
                    app.handle_key(
                        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
                        &tx,
                        &logs,
                    )
                    .unwrap();
                }
                app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
                app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                let copied = take_test_clipboard_text().unwrap();
                assert!(copied.contains("## My plan"));
                assert!(!copied.contains("Several subsystems"));
                let area = app
                    .pending_completion_result_dialog()
                    .unwrap()
                    .plan_reading
                    .hit
                    .as_ref()
                    .map_or(
                        app.layout
                            .completion_result_body_hit
                            .as_ref()
                            .unwrap()
                            .dialog_area,
                        |h| h.dialog_area,
                    );
                click_title(&mut app, area, if expanded { "x" } else { &label });
                assert!(app.dialog_body_selection.is_none());
            }
            assert!(!render_to_text(&mut app, 130, 32).contains("Why this rating?"));
        }
    }
}

#[test]
fn xhigh_difficulty_highlights_x_across_surfaces_themes_and_overrides_without_io() {
    let mut palettes = crate::tui::config::THEME_INFOS
        .iter()
        .map(|info| (info.id, (info.palette)()))
        .collect::<Vec<_>>();
    let mut custom = ThemePalette::dark();
    custom.text = Color::Rgb(101, 102, 103);
    custom.border = Color::Rgb(111, 112, 113);
    custom.accent = Color::Rgb(121, 122, 123);
    custom.error = Color::Rgb(131, 132, 133);
    palettes.push(("custom", custom));
    let mut shared = ThemePalette::light();
    shared.accent = Color::Rgb(141, 142, 143);
    shared.error = shared.accent;
    palettes.push(("shared-accent-error", shared));

    for (theme, palette) in palettes {
        for archived in [false, true] {
            let score = if archived { 10 } else { 9 };
            let (_temp, root) = temp_root();
            let mut app = test_app(root.clone());
            let (mut run, _) =
                single_artifact_recent_task(&root, "plan", "plan.md", "## My plan\n\nDo work.");
            run.metadata.step_executions[0].difficulty = Some(xhigh_classification(score));
            let card = TaskCardSelection::Recent(run.metadata.id);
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
            app.palette = palette;
            app.recent_tasks = vec![run];
            let separator = if archived { "-" } else { "·" };
            let expected_title = format!("Difficulty: {score}/10 {separator} xHigh");
            let io_guard = crate::tui::guarded_fs::forbid_io();
            let assert_value_cell = |cell: &Cell, ch: char| {
                let is_x = ch == 'x';
                assert_eq!(
                    cell.fg,
                    if is_x { palette.accent } else { palette.error },
                    "{theme} archived={archived} {expected_title}"
                );
                assert!(cell.modifier.contains(Modifier::BOLD));
                assert!(cell.modifier.contains(Modifier::UNDERLINED));
            };

            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 160, 44);
                let area = main_hit_with_scope(&app, scope, |kind| {
                    matches!(kind, MainContentHitKind::Difficulty(..))
                })
                .area;
                assert_eq!(
                    usize::from(area.width),
                    expected_title.chars().count(),
                    "{theme} archived={archived}"
                );
                for (i, ch) in expected_title.chars().enumerate() {
                    let cell = &buffer[(area.x + i as u16, area.y)];
                    assert_eq!(cell.symbol(), ch.to_string());
                    if i < "Difficulty: ".len() {
                        assert_eq!(cell.fg, palette.text, "{theme} archived={archived}");
                        assert!(!cell.modifier.contains(Modifier::BOLD));
                        assert!(!cell.modifier.contains(Modifier::UNDERLINED));
                    } else {
                        assert_value_cell(cell, ch);
                    }
                }
            }

            let hit = main_hit_with_scope(&app, scope, |kind| {
                matches!(kind, MainContentHitKind::Difficulty(..))
            })
            .area;
            app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
            assert!(app.pending_completion_result_dialog().is_some());
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 160, 44);
                let body = app
                    .layout
                    .completion_result_body_hit
                    .as_ref()
                    .unwrap()
                    .clone();
                let y = body.dialog_area.y;
                let (x, _) = text_position_in_row(&buffer, &expected_title, y)
                    .unwrap_or_else(|| panic!("{}", buffer_to_text(&buffer)));
                for (i, ch) in expected_title.chars().enumerate() {
                    let cell = &buffer[(x + i as u16, y)];
                    assert_eq!(cell.symbol(), ch.to_string());
                    if i < "Difficulty: ".len() {
                        assert_eq!(cell.fg, palette.border, "{theme} archived={archived}");
                        assert!(!cell.modifier.contains(Modifier::BOLD));
                        assert!(!cell.modifier.contains(Modifier::UNDERLINED));
                    } else {
                        assert_value_cell(cell, ch);
                    }
                }
                assert!(buffer_area_text(&buffer, body.text_area).contains("Several subsystems."));
            }
            let close = app.layout.completion_result_button_hits[0].area;
            app.handle_mouse_event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                close.x,
                close.y,
            ));
            assert!(app.pending_completion_result_dialog().is_none());

            drop(io_guard);
            click_step(&mut app, scope, card);
            let _guard = crate::tui::guarded_fs::forbid_io();
            let collapsed = format!(
                "{} Difficulty: {score}/10 {separator} xHigh",
                if archived { ">" } else { "▸" }
            );
            let expanded_label = format!(
                "{} Difficulty: {score}/10 {separator} xHigh",
                if archived { "v" } else { "▾" }
            );
            for expanded in [false, true] {
                let expected = if expanded {
                    &expanded_label
                } else {
                    &collapsed
                };
                for _ in 0..2 {
                    let buffer = render_to_buffer(&mut app, 160, 44);
                    let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
                    let area = app
                        .pending_completion_result_dialog()
                        .unwrap()
                        .plan_reading
                        .hit
                        .as_ref()
                        .map_or(hit.dialog_area, |h| h.dialog_area);
                    let text = buffer_area_text(&buffer, area);
                    assert_eq!(
                        text.contains("Why this rating?"),
                        expanded,
                        "{theme} archived={archived}"
                    );
                    let x = area.right() - 1 - expected.chars().count() as u16;
                    for (i, ch) in expected.chars().enumerate() {
                        let cell = &buffer[(x + i as u16, area.y)];
                        assert_eq!(cell.symbol(), ch.to_string());
                        if i < "▸ Difficulty: ".chars().count() {
                            assert_eq!(cell.fg, palette.text, "{theme} archived={archived}");
                            assert!(!cell.modifier.contains(Modifier::BOLD));
                            assert!(!cell.modifier.contains(Modifier::UNDERLINED));
                        } else {
                            assert_value_cell(cell, ch);
                        }
                    }
                }
                if !expanded {
                    let area = {
                        let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
                        app.pending_completion_result_dialog()
                            .unwrap()
                            .plan_reading
                            .hit
                            .as_ref()
                            .map_or(hit.dialog_area, |h| h.dialog_area)
                    };
                    click_title(&mut app, area, &collapsed);
                }
            }
        }
    }
}

#[test]
fn unavailable_difficulty_badge_stays_plain_without_io() {
    for (theme, palette) in crate::tui::config::THEME_INFOS
        .iter()
        .map(|info| (info.id, (info.palette)()))
    {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Plan body");
        run.metadata.step_executions[0].difficulty = Some(PlanClassification::Skipped {
            warning: "Assessment unavailable.".into(),
        });
        app.open_core_tab(MainView::Dashboard);
        app.palette = palette;
        app.recent_tasks = vec![run];
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 160, 44);
            let area = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
                matches!(kind, MainContentHitKind::Difficulty(..))
            })
            .area;
            let label = buffer_row_text(&buffer, area.y, area.x, area.width);
            assert_eq!(label.trim(), "Difficulty unavailable", "{theme}");
            for (i, ch) in label.trim().chars().enumerate() {
                let cell = &buffer[(area.x + i as u16, area.y)];
                assert_eq!(cell.symbol(), ch.to_string());
                assert_eq!(cell.fg, palette.text, "{theme}");
                assert!(!cell.modifier.contains(Modifier::BOLD));
                assert!(!cell.modifier.contains(Modifier::UNDERLINED));
            }
        }
    }
}

#[test]
fn disabled_review_forecast_shows_only_step_and_disabled_label() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "## My plan");
    run.metadata.step_executions[0].difficulty = Some(classification(Difficulty::High));
    let mut disabled = recorded_request().selection;
    disabled.disabled = true;
    disabled.step = "review".into();
    disabled.role = None;
    disabled.model = None;
    disabled.effort = None;
    disabled.manual = false;
    run.metadata.step_executions[0].forecast.push(disabled);
    let forecast = model_execution::Forecast::new(Some(&run.metadata.step_executions[0]));
    assert_eq!(
        forecast.rows(),
        &[[
            "Review — Disabled".to_owned(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ]]
    );
}

#[test]
fn omitted_difficulty_hides_badge_and_toggle_and_keeps_forecast_in_artifacts() {
    let (_temp, root) = temp_root();
    let (mut completed, _) =
        single_artifact_recent_task(&root, "plan", "plan.md", "## Plan\n\nDo work.");
    let plan_sequence = completed.metadata.step_executions[0].sequence;
    let mut manual = recorded_request().selection;
    manual.step = "implement".into();
    manual.role = Some(HarnessRole::ImplementMedium);
    manual.manual = true;
    manual.plan = Some(plan_sequence);
    manual.difficulty = None;
    let mut disabled = recorded_request().selection;
    disabled.step = "review".into();
    disabled.role = None;
    disabled.model = None;
    disabled.effort = None;
    disabled.manual = false;
    disabled.disabled = true;
    disabled.plan = Some(plan_sequence);
    disabled.difficulty = None;
    completed.metadata.step_executions[0].difficulty = None;
    completed.metadata.step_executions[0].forecast = vec![manual, disabled];

    let forecast = model_execution::Forecast::new(Some(&completed.metadata.step_executions[0]));
    assert_eq!(forecast.rows()[0][0], "Implement");
    assert_eq!(forecast.rows()[0][4], "Manual");
    assert_eq!(forecast.rows()[1][0], "Review — Disabled");
    let details = model_execution::selection_details(
        &completed.metadata,
        &completed.metadata.step_executions[0],
    );
    assert!(details.contains("Original forecast"), "{details}");
    assert!(details.contains("Implement / Codex /"), "{details}");
    assert!(details.contains("/ Manual"), "{details}");
    assert!(details.contains("Review — Disabled"), "{details}");
    assert!(!details.contains("Difficulty"), "{details}");

    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Dashboard);
    app.recent_tasks = vec![completed.clone()];
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 160, 44);
            assert!(!text.contains("Difficulty:"), "{text}");
            assert!(!text.contains("Difficulty unavailable"), "{text}");
        }
        assert!(
            app.layout
                .main_content_hits
                .iter()
                .all(|hit| !matches!(&hit.kind, MainContentHitKind::Difficulty(..)))
        );
    }

    app.show_step_preview(CompletionResultDialog::for_step(
        &completed,
        "plan",
        Some(&completed.metadata.step_executions[0]),
        None,
    ));
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 36);
        assert!(text.contains("Do work."), "{text}");
        assert!(!text.contains("Why this rating?"), "{text}");
        assert!(!text.contains("Difficulty"), "{text}");
    }

    let mut approval = waiting_question_task_with_id(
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
    fs::write(step_artifact_path(&approval, "plan"), "Plan body").unwrap();
    let application_plan = &mut approval.metadata.step_executions[0];
    application_plan.difficulty = None;
    application_plan.forecast = completed.metadata.step_executions[0].forecast.clone();
    ArtifactStore::find_from(&root, approval.metadata.id)
        .unwrap()
        .replace_metadata(&approval.metadata)
        .unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(approval.metadata.id));
    app.recent_tasks = vec![approval];
    project_fixture_tasks(&mut app);
    app.icon_mode = IconMode::Unicode;
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 36);
        assert!(text.contains("Plan Checkpoint"), "{text}");
        assert!(!text.contains("Why this rating?"), "{text}");
        assert!(!text.contains("Difficulty"), "{text}");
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
    let mut saved = recorded_request().selection;
    saved.step = "implement".into();
    saved.role = Some(HarnessRole::ImplementHigh);
    saved.model = Some("long-model-name".repeat(10));
    run.metadata.step_executions[0].forecast.push(saved);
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
        assert!(text.contains("▾ Difficulty: High"));
        assert!(text.contains("Why this rating?"));
    }
    key(&mut app, KeyCode::PageDown);
    render_to_text(&mut app, 110, 24);
    let row = approval_body_scroll(&app);
    assert!(row > 0);
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Enter);
    assert!(app.pending_user_question_dialog().is_some());
    assert!(app.plan_approval_feedback.is_none());
    render_to_text(&mut app, 110, 24);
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
    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(!render_to_text(&mut app, 110, 24).contains("Why this rating?"));
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    assert!(app.dialog_body_selection.is_some());
    let popup = area(&app);
    click_title(&mut app, popup, "Difficulty: High");
    assert!(app.dialog_body_selection.is_none());
    for _ in 0..2 {
        let text = render_to_text(&mut app, 110, 24);
        assert!(text.contains("Why this rating?"));
        assert!(text.contains("▾ Difficulty: High"));
        assert_eq!(approval_body_scroll(&app), row);
        assert_eq!(app.plan_approval_feedback.as_ref().unwrap().edit.text, "x");
    }
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.contains("- Passage 001") && !copied.contains("Original forecast"));
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Enter);
    assert!(app.plan_approval_feedback.is_some());
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    render_to_text(&mut app, 110, 24);
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let copied = take_test_clipboard_text().unwrap();
    assert!(
        copied
            .contains("> Several subsystems.\n> Test recovery carefully.\n\n## Original forecast")
    );
    assert!(copied.contains("| Implement | Codex |"));
    assert!(!copied.contains("Passage"));
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::PageDown);
    render_to_text(&mut app, 110, 24);
    let expanded_scroll = approval_body_scroll(&app);
    assert!(expanded_scroll > 0);
    key(&mut app, KeyCode::Left);
    key(&mut app, KeyCode::Char('d'));
    key(&mut app, KeyCode::Char('D'));
    for expanded in [false, true] {
        app.handle_key(
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
            &tx,
            &logs,
        )
        .unwrap();
        assert_eq!(
            render_to_text(&mut app, 110, 24).contains("Why this rating?"),
            expanded
        );
        let edit = &app.plan_approval_feedback.as_ref().unwrap().edit;
        assert_eq!((edit.text.as_str(), edit.cursor), ("dDx", 2));
    }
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
    assert_eq!(
        app.plan_approval_feedback.as_ref().unwrap().edit.text,
        "dDx"
    );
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
    key(&mut app, KeyCode::Char('d'));
    render_to_buffer(&mut app, 52, 24);
    render_to_buffer(&mut app, 110, 24);
    assert_eq!(approval_body_scroll(&app), expanded_scroll);
    assert!(app.dialog_body_selection.is_none());
    assert!(!render_to_text(&mut app, 65, 9).contains("Why this rating?"));
    key(&mut app, KeyCode::Char('d'));
    assert!(render_to_text(&mut app, 65, 9).contains("Why this rating?"));
    assert!(app.layout.approval_button_hits.is_empty());
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Esc);
    assert!(render_to_text(&mut app, 110, 24).contains("Plan Checkpoint"));
    assert_eq!(approval_body_scroll(&app), expanded_scroll);
}

#[test]
fn plan_approval_model_picker_anchors_to_focused_value() {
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
    run.metadata
        .set_test_graph(WorkflowGraph::new(steps).unwrap());
    run.metadata.serial = true;
    run.metadata.runtime_options = Some(TaskOptions::serial());
    let plan = &mut run.metadata.step_executions[0];
    plan.difficulty = Some(classification(Difficulty::High));
    for step in ["implement", "review"] {
        let mut selection = recorded_request().selection;
        selection.step = step.into();
        if step == "review" {
            selection.harness = HarnessKind::Antigravity;
            selection.model = None;
            selection.effort = None;
        }
        plan.forecast.push(selection);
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
            .unwrap();
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        assert!(render_to_text(&mut app, 110, 24).contains("Why this rating?"));
    }
    let focused_anchor = |app: &TuiApp| {
        let editor = &app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor;
        let mut rects = editor
            .hits
            .iter()
            .filter(|(_, control)| *control == (0, 2))
            .map(|(rect, _)| *rect);
        let first = rects.next().expect("focused model fragments");
        rects.fold(first, |anchor, rect| Rect {
            x: anchor.x.min(rect.x),
            y: anchor.y.min(rect.y),
            width: anchor.right().max(rect.right()) - anchor.x.min(rect.x),
            height: anchor.bottom().max(rect.bottom()) - anchor.y.min(rect.y),
        })
    };
    let assert_anchored = |app: &TuiApp| {
        let picker = app.layout.model_picker.expect("plan model picker").area;
        let anchor = focused_anchor(app);
        assert_eq!(
            picker.x,
            anchor.x.min(110u16.saturating_sub(picker.width)),
            "picker {picker:?} anchor {anchor:?}"
        );
        assert!(
            picker.y == anchor.bottom() || picker.bottom() == anchor.y,
            "picker {picker:?} anchor {anchor:?}"
        );
        picker
    };

    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Right);
    render_to_text(&mut app, 110, 24);
    key(&mut app, KeyCode::Enter);
    render_to_text(&mut app, 110, 24);
    let picker = assert_anchored(&app);
    assert!(picker.width <= 56);
    for ch in "astra".chars() {
        key(&mut app, KeyCode::Char(ch));
        render_to_text(&mut app, 110, 24);
    }
    assert_eq!(
        assert_anchored(&app).width,
        picker.width,
        "width stays stable while filtering"
    );
    key(&mut app, KeyCode::Esc);
    render_to_text(&mut app, 110, 24);
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .model_picker_open()
    );

    let fragment = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .editor
        .hits
        .iter()
        .find(|(_, control)| *control == (0, 2))
        .map(|(rect, _)| *rect)
        .expect("model fragment");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        fragment.x,
        fragment.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        fragment.x,
        fragment.y,
    ));
    render_to_text(&mut app, 110, 24);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .model_picker_open()
    );
    assert_anchored(&app);
}

#[test]
fn plan_approval_forecast_preserves_selection_and_checks_saved_plan() {
    let (_temp, root) = temp_root();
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
    steps[1].harness_role = Some(HarnessRole::ImplementHigh);
    run.metadata
        .set_test_graph(WorkflowGraph::new(steps).unwrap());
    run.metadata.step_executions[0].difficulty = Some(classification(Difficulty::High));
    let path = step_artifact_path(&run, "plan");
    let plan = numbered_plan_lines(100);
    fs::write(&path, &plan).unwrap();
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    let config = crate::harness_config::config_path(&root);
    write_json(
        &config,
        &json!({
            "harness_profiles":{"custom":{"harness":"codex","model":"planned-model"}},
            "roles":{"implement_high":"custom"}
        }),
    )
    .unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let hit = |app: &TuiApp| app.layout.approval_body_hit.as_ref().unwrap().text_area;
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let frame = render_to_text(&mut app, 110, 32);
        assert!(!frame.contains("planned-model"), "{frame}");
        app.handle_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        render_to_text(&mut app, 110, 32);
        let area = hit(&app);
        for (kind, offset) in [
            (MouseEventKind::Down(MouseButton::Left), 0),
            (MouseEventKind::Drag(MouseButton::Left), 20),
            (MouseEventKind::Up(MouseButton::Left), 20),
        ] {
            app.handle_mouse_event(mouse(kind, area.x + offset, area.y));
        }
        let passage = format!("plan body line {:03}", approval_body_scroll(&app) + 1);
        for height in [32, 19, 19, 32] {
            let buffer = render_to_buffer(&mut app, 110, height);
            let area = hit(&app);
            let first = buffer_row_text(&buffer, area.y, area.x, area.width);
            assert!(first.contains(&passage), "{first} vs {passage}");
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            assert!(take_test_clipboard_text().unwrap().contains(&passage));
        }
    }
    fs::write(&config, "{").unwrap();
    app.refresh_tasks();
    let frame = render_to_text(&mut app, 110, 32);
    assert!(
        !frame.contains("planned-model") && !frame.contains("Configuration unavailable"),
        "{frame}"
    );
    let retry = |app: &mut TuiApp| {
        let button = approval_button_hit(app, ApprovalButton::Retry);
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                button.area.x,
                button.area.y,
            ),
            &tx,
            &logs,
        )
        .unwrap();
    };
    fs::write(&path, "Changed").unwrap();
    retry(&mut app);
    assert!(app.plan_approval_feedback.is_none());
    assert!(
        app.status_message
            .as_deref()
            .unwrap()
            .contains("question changed")
    );
    fs::write(path, plan).unwrap();
    fs::write(config, "{}").unwrap();
    app.refresh_tasks();
    let frame = render_to_text(&mut app, 110, 32);
    assert!(!frame.contains("Expected execution") && !frame.contains("planned-model"));
    retry(&mut app);
    assert!(app.plan_approval_feedback.is_some());
    app.max_active_tasks = 0;
    for code in [KeyCode::Char('x'), KeyCode::Enter] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    }
    let store = ArtifactStore::find_from(&app.state_dir, run.metadata.id).unwrap();
    assert_eq!(
        store
            .latest_plan_revision("plan")
            .unwrap()
            .unwrap()
            .feedback,
        "x"
    );
}

#[test]
fn plan_preview_difficulty_focus_scroll_and_compact_resize() {
    let (_temp, root) = temp_root();
    let (mut run, _) =
        single_artifact_recent_task(&root, "plan", "plan.md", &numbered_plan_lines(80));
    run.metadata.step_executions[0].difficulty = Some(PlanClassification::Skipped {
        warning: "Saved warning.\n".repeat(60),
    });
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "plan",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    let rating = |app: &TuiApp| {
        app.pending_completion_result_dialog()
            .unwrap()
            .plan_reading
            .hit
            .clone()
            .unwrap()
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    assert!(render_to_text(&mut app, 100, 30).contains("Difficulty unavailable"));
    key(&mut app, KeyCode::Char('d'));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let upper = rating(&app);
    let lower = app.layout.completion_result_body_hit.clone().unwrap();
    assert_eq!(upper.dialog_area.bottom(), lower.dialog_area.y);
    assert_eq!(upper.dialog_area.width, lower.dialog_area.width);
    assert!(
        upper.dialog_area.height * 5 <= (upper.dialog_area.height + lower.dialog_area.height) * 2
    );
    assert_eq!(
        buffer[(lower.dialog_area.x, lower.dialog_area.y)].fg,
        app.palette.accent
    );
    assert!(buffer_area_text(&buffer, upper.text_area).contains("Saved warning"));
    let (x, y) = (upper.text_area.x, upper.text_area.y);
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, x, y));
    key(&mut app, KeyCode::Down);
    render_to_text(&mut app, 100, 30);
    assert!(rating(&app).scroll > 0);
    assert_eq!(
        app.layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .scroll,
        1
    );
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, y));
    key(&mut app, KeyCode::End);
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_eq!(
        buffer[(upper.dialog_area.x, upper.dialog_area.y)].fg,
        app.palette.accent
    );
    assert_eq!(rating(&app).scroll, upper.max_scroll);
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.contains("Saved warning") && !copied.contains("Original forecast"));
    key(&mut app, KeyCode::Char('d'));
    assert!(app.dialog_body_selection.is_none());
    render_to_text(&mut app, 100, 30);
    key(&mut app, KeyCode::Char('d'));
    render_to_text(&mut app, 100, 30);
    assert_eq!(rating(&app).scroll, upper.max_scroll);
    assert!(!render_to_text(&mut app, 60, 9).contains("Why this rating?"));
    key(&mut app, KeyCode::Char('d'));
    assert!(render_to_text(&mut app, 60, 9).contains("Why this rating?"));
    assert!(app.layout.completion_result_button_hits.is_empty());
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Esc);
    assert!(!render_to_text(&mut app, 60, 9).contains("Why this rating?"));
    assert!(render_to_text(&mut app, 100, 30).contains("Why this rating?"));
    assert_eq!(rating(&app).scroll, upper.max_scroll);
    for h in [4, 6, 8] {
        render_to_text(&mut app, 32, h);
        key(&mut app, KeyCode::Char('d'));
        render_to_text(&mut app, 32, h);
        assert_eq!(rating(&app).dialog_area.height, h);
        key(&mut app, KeyCode::Esc);
        render_to_text(&mut app, 32, h);
        assert!(app.layout.completion_result_body_hit.is_some());
    }
}

#[test]
fn plan_preview_difficulty_explains_missing_subtasks_without_changing_score() {
    use crate::artifacts::Breakdown;
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "# Plan");
    let (mut app, tx, logs) = test_app_with_channels(root);
    for (breakdown, message) in [
        (
            Breakdown::Indivisible {
                reason: "One coordinated change.".into(),
            },
            "No split suggested. One coordinated change.",
        ),
        (Breakdown::Unavailable {}, "Subtask suggestions unavailable"),
    ] {
        let mut rating = xhigh_classification(9);
        if let PlanClassification::Scored(score) = &mut rating {
            score.breakdown = Some(breakdown);
        }
        run.metadata.step_executions[0].difficulty = Some(rating);
        app.show_step_preview(CompletionResultDialog::for_step(
            &run,
            "plan",
            Some(&run.metadata.step_executions[0]),
            None,
        ));
        let _guard = crate::tui::guarded_fs::forbid_io();
        render_to_text(&mut app, 140, 44);
        for code in [
            KeyCode::Char('d'),
            KeyCode::Tab,
            KeyCode::End,
            KeyCode::Char('t'),
        ] {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
            render_to_text(&mut app, 140, 44);
        }
        assert!(app.subtasks.is_none());
        let frame = render_to_text(&mut app, 140, 44);
        assert!(frame.contains("9/10") && frame.contains(message), "{frame}");
        assert!(!frame.contains("Subtasks ("));
    }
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
    key(&mut app, KeyCode::Char('D'));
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
    run.metadata.step_executions[0].difficulty = Some(subtasks_classification());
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
            assert!(text.contains("Subtasks (2)"), "{text}");
        }
        let popup = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .hit
            .as_ref()
            .unwrap()
            .dialog_area;
        click_title(&mut app, popup, "xHigh");
        assert!(!render_to_text(&mut app, 140, 44).contains("Why this rating?"));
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
    assert!(text.contains("Why this rating?"));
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
        let mut saved = recorded_request().selection;
        saved.step = "implement".into();
        saved.role = Some(HarnessRole::ImplementMedium);
        run.metadata.step_executions[0].forecast.push(saved);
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
        app.set_shared_composer_expanded(true);
        let stale = seed_modal_dismissal_composer_draft(&mut app, "keep draft");
        let color = match rating {
            Difficulty::High | Difficulty::XHigh => app.palette.error,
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
            if scrolled {
                assert!(buffer_to_text(&buffer).contains("Original forecast"));
            }
            let body = app.layout.completion_result_body_hit.as_ref().unwrap();
            let y = body.dialog_area.y;
            let scroll = app.pending_completion_result_dialog().unwrap().body_scroll;
            assert_eq!(scroll > 0, scrolled);
            let title = format!("{expected} {}-", scroll + 1);
            let (x, _) = text_position_in_row(&buffer, &title, y).unwrap();
            assert_label(&buffer, x, y, app.palette.border);
        }
        for width in [160, 48, 160] {
            render_to_buffer(&mut app, width, 44);
            app.handle_completion_result_dialog_key(KeyEvent::new(
                KeyCode::End,
                KeyModifiers::NONE,
            ));
            let buffer = render_to_buffer(&mut app, width, 44);
            assert_forecast(&buffer, app.palette.text, width == 48);
            app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            assert!(
                take_test_clipboard_text()
                    .unwrap()
                    .contains(FORECAST_MARKDOWN)
            );
            app.clear_dialog_body_selection();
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
fn difficulty_scored_badge_and_historical_execution_use_cached_plan() {
    for archived in [false, true] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Edit");
        let plan = &mut run.metadata.step_executions[0];
        plan.difficulty=Some(crate::artifacts::Assessment::parse(&serde_json::json!({
            "difficulty":5,"architectural_interactions":1,"implementation_complexity":1,
            "defect_risk":2,"verification_difficulty":0,"material_risks":["security_permissions"],
            "reason":"Changes permission checks. Test unauthorized access."
        })).unwrap());
        let mut selection = recorded_request().selection;
        selection.role = Some(HarnessRole::ImplementHigh);
        selection.difficulty = Some(Difficulty::High);
        selection.step = "implement".into();
        selection.plan = Some(plan.sequence);
        plan.forecast.push(selection.clone());
        let mut manual = selection.clone();
        manual.step = "review".into();
        manual.manual = true;
        plan.forecast.push(manual);
        if archived {
            app.dashboard_max_age_hours = 1;
            app.dashboard_max_age_hours_config = Some(1);
            run.metadata.updated_at -= time::Duration::hours(24);
            app.open_core_tab(MainView::ArchivedTasks);
            app.icon_mode = IconMode::Ascii;
        } else {
            app.icon_mode = IconMode::Unicode;
        }
        app.recent_tasks = vec![run];
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let frame = render_to_text(&mut app, 160, 44);
            assert!(
                frame.contains(if archived {
                    "Difficulty: 7/10 - High"
                } else {
                    "Difficulty: 7/10 · High"
                }),
                "{frame}"
            );
        }
        let scope = if archived {
            TaskDetailHitScope::ArchivedTasks
        } else {
            TaskDetailHitScope::Dashboard
        };
        let hit = main_hit_with_scope(&app, scope, |kind| {
            matches!(kind, MainContentHitKind::Difficulty(..))
        });
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        let text = render_to_text(&mut app, 160, 55);
        assert!(
            text.contains(if archived {
                "Raw score 5/10 -> 7/10 minimum"
            } else {
                "Raw score 5/10 → 7/10 minimum"
            }),
            "{text}"
        );
        let meta = &mut app.recent_tasks[0].metadata;
        meta.record_step_execution_start("implement", 1, OffsetDateTime::now_utc());
        let mut request = recorded_request();
        request.owner = meta.step_executions[1].sequence;
        request.selection = selection;
        meta.step_executions[1].requests.push(request);
        meta.record_step_execution_start("plan", 2, OffsetDateTime::now_utc());
        meta.step_executions[2].difficulty = Some(classification(Difficulty::Low));
        let details = model_execution::selection_details(meta, &meta.step_executions[1]);
        for expected in [
            "7/10 · High",
            "security permissions",
            "Original forecast",
            "Manual",
        ] {
            assert!(details.contains(expected), "{details}");
        }
        assert!(!details.contains("Several subsystems"));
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

#[test]
fn saved_forecast_across_difficulty_views() {
    for rating in [
        Some(Difficulty::High),
        Some(Difficulty::Medium),
        Some(Difficulty::Low),
        None,
    ] {
        for saved in [true, false] {
            let (_temp, root) = temp_root();
            let label = rating.map_or_else(
                || "Difficulty unavailable".into(),
                |r| format!("Difficulty: {r:?}"),
            );
            let mut approval = waiting_question_task_with_id(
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
            fs::write(step_artifact_path(&approval, "plan"), "Plan body").unwrap();
            let (mut completed, _) =
                single_artifact_recent_task(&root, "plan", "plan.md", "Plan body");
            for run in [&mut approval, &mut completed] {
                let plan = &mut run.metadata.step_executions[0];
                plan.difficulty = Some(rating.map_or_else(
                    || PlanClassification::Skipped {
                        warning: "Assessment failed".into(),
                    },
                    classification,
                ));
                if saved {
                    let mut selection = recorded_request().selection;
                    selection.step = "implement".into();
                    selection.role = Some(HarnessRole::ImplementMedium);
                    selection.model = Some("long-model-name".repeat(12));
                    plan.forecast.push(selection);
                }
            }
            completed.metadata.record_step_execution_start(
                "implement",
                1,
                OffsetDateTime::now_utc(),
            );
            let mut later = recorded_request();
            later.owner = 2;
            later.selection.step = "implement".into();
            later.selection.plan = Some(1);
            completed.metadata.step_executions[1].requests.push(later);
            ArtifactStore::find_from(&root, approval.metadata.id)
                .unwrap()
                .replace_metadata(&approval.metadata)
                .unwrap();
            let mut app = test_app(root.clone());
            app.selected_task_card = Some(TaskCardSelection::Recent(approval.metadata.id));
            app.recent_tasks = vec![approval];
            project_fixture_tasks(&mut app);
            let check = |app: &mut TuiApp, standalone: bool| {
                let _guard = crate::tui::guarded_fs::forbid_io();
                for _ in 0..2 {
                    let buffer = render_to_buffer(app, 120, 44);
                    let frame = buffer_to_text(&buffer);
                    if saved && standalone {
                        let (x, y) = text_position(&buffer, "Model:").unwrap();
                        assert!(buffer[(x + 5, y)].modifier.contains(Modifier::BOLD));
                        let pos = text_position(&buffer, "long-model-name").unwrap();
                        assert!(!buffer[pos].modifier.contains(Modifier::BOLD));
                    }
                    assert!(frame.contains("Why this rating?"), "{frame}");
                    assert_eq!(frame.contains("Original forecast"), saved, "{frame}");
                    assert_eq!(frame.contains("Step: Implement"), saved, "{frame}");
                    assert!(!frame.contains("Latest attempt"));
                }
            };

            check(&mut app, false);
            for standalone in [false, true] {
                let mut app = test_app(root.clone());
                app.open_core_tab(MainView::Dashboard);
                app.recent_tasks = vec![completed.clone()];
                if standalone {
                    render_to_text(&mut app, 160, 44);
                    let area = main_hit_with_scope(&app, TaskDetailHitScope::Dashboard, |kind| {
                        matches!(kind, MainContentHitKind::Difficulty(..))
                    })
                    .area;
                    app.handle_mouse_event(mouse(
                        MouseEventKind::Down(MouseButton::Left),
                        area.x,
                        area.y,
                    ));
                } else {
                    click_step(
                        &mut app,
                        TaskDetailHitScope::Dashboard,
                        TaskCardSelection::Recent(completed.metadata.id),
                    );
                    render_to_text(&mut app, 120, 44);
                    let area = app
                        .layout
                        .completion_result_body_hit
                        .as_ref()
                        .unwrap()
                        .dialog_area;
                    click_title(&mut app, area, &label);
                }
                check(&mut app, standalone);
            }
        }
    }
}

#[test]
fn history_attempt_usage_reconciles_and_keeps_numbering_and_markdown() {
    use crate::artifacts::{
        AuxiliaryTranscript, RequestUsageRecord, TranscriptRequest, TranscriptStatus,
    };
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let now = OffsetDateTime::now_utc();
    let second = run.metadata.record_step_execution_start("plan", 2, now);
    run.metadata.steps[0].attempts = 2;
    run.metadata.complete_step_execution(second, now);
    let mut first_request = recorded_request();
    first_request.owner = 1;
    first_request.index = 1;
    run.metadata.step_executions[0].requests.push(first_request);
    let mut second_request = recorded_request();
    second_request.owner = second;
    second_request.index = 1;
    second_request.selection.effort = Some("low".into());
    run.metadata.step_executions[1]
        .requests
        .push(second_request);
    let mut explanation = crate::tui::explain::sample_usage(1, now);
    explanation.usage = StepUsageMetrics {
        tokens_written: 25_000,
        ..Default::default()
    };
    run.metadata.steps[0]
        .explanation_usage
        .push(explanation.clone());
    run.metadata.step_executions[0]
        .transcripts
        .push(AuxiliaryTranscript {
            request: TranscriptRequest::Explain {
                number: 1,
                request_id: explanation.request_id,
            },
            status: TranscriptStatus::Completed,
        });
    let request = |turn: &str, input, output, cached| RequestUsageRecord {
        thread_id: Some("thread".into()),
        turn_id: Some(turn.into()),
        model: Some("gpt-5.3-codex".into()),
        service_tier: Some("standard".into()),
        input_tokens: input,
        output_tokens: output,
        cached_input_tokens: cached,
        cache_write_input_tokens: Some(0),
        ..Default::default()
    };
    let mut main = dashboard_harness_invocation_audit(
        "plan",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_written: 100,
            tokens_cached: 50,
            ..Default::default()
        },
    );
    main.request_usage = vec![request("main", 1_000_000, 100, 50)];
    let mut classification = dashboard_harness_invocation_audit(
        "plan_difficulty",
        2,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 200_000,
            tokens_written: 20,
            tokens_cached: 10,
            ..Default::default()
        },
    );
    classification.request_usage = vec![request("classification", 200_000, 20, 10)];
    let mut retry = dashboard_harness_invocation_audit(
        "plan",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 500_000,
            tokens_written: 50,
            tokens_cached: 5,
            ..Default::default()
        },
    );
    retry.attempt = 2;
    retry.request_usage = vec![request("retry", 500_000, 50, 5)];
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
    write_json(&first_path, &[main, classification]).unwrap();
    fs::create_dir_all(second_path.parent().unwrap()).unwrap();
    write_json(&second_path, &[retry]).unwrap();
    let id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    project_fixture_tasks(&mut app);
    let projection = &app.dashboard_task_projections[&id];
    let first_usage = &projection.executions[&1].usage;
    let second_usage = &projection.executions[&second].usage;
    assert!(!first_usage.unavailable && !second_usage.unavailable);
    assert_eq!(first_usage.tokens.input.value, Some(1_200_000));
    assert_eq!(first_usage.tokens.output.value, Some(25_120));
    assert_eq!(first_usage.tokens.cached.value, Some(60));
    assert_eq!(second_usage.tokens.input.value, Some(500_000));
    assert_eq!(second_usage.tokens.output.value, Some(50));
    assert_eq!(second_usage.tokens.cached.value, Some(5));
    let expected = first_usage.cost.amount().unwrap() + second_usage.cost.amount().unwrap();
    let step = &projection.steps["plan"];
    assert!((step.cost.known_usd - expected).abs() < 1e-9);
    assert!((projection.cost.known_usd - expected).abs() < 1e-9);
    let rows =
        model_execution::history_with_usage(&run.metadata, false, &app.execution_usage_map(id));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].settings[0].step, "Plan #1");
    assert_eq!(rows[0].settings[0].tokens_in, "1.2M");
    assert_eq!(rows[0].settings[0].tokens_out, "25.1k");
    assert_eq!(rows[0].settings[0].cached, "60");
    assert_eq!(rows[1].settings[0].step, "Plan #2");
    assert_eq!(rows[1].settings[0].tokens_in, "500.0k");
    assert_eq!(rows[1].settings[0].tokens_out, "50");
    assert_eq!(rows[1].settings[0].cached, "5");
    let history = model_execution::StepHistory::capture_with_usage(
        &run.metadata,
        "plan",
        &app.execution_usage_map(id),
    )
    .unwrap();
    assert_eq!(history.rows[0].settings[0].step, "Plan #1");
    assert_eq!(history.rows[1].settings[0].step, "Plan #2");
    assert!(history.markdown.starts_with(
        "| Step | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
    ));
    assert!(history.markdown.contains("| Plan #1 |"));
    assert!(history.markdown.contains("1.2M"));
    app.open_task_tab(id);
    let tab = app.active_tab_id().unwrap();
    app.activate_task_output_index(tab, 0);
    let frame = render_to_text(&mut app, 300, 40);
    for header in [
        "Step",
        "Cost",
        "In",
        "Out",
        "Cached",
        "Provider",
        "Model",
        "Effort",
        "Confirmed",
    ] {
        assert!(frame.contains(header), "missing {header}: {frame}");
    }
    app.copy_selected_artifact_file(tab);
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.starts_with(
        "| Step | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed |"
    ));
    assert!(copied.contains("| Plan #1 |"));
    assert!(copied.contains("1.2M"));
    let first = first_execution_folder(&mut app, tab);
    app.activate_task_output_index(tab, first);
    let frame = render_to_text(&mut app, 180, 32);
    assert!(frame.contains("Attempt cost:"), "{frame}");
    assert!(frame.contains("Tokens in: 1200000"), "{frame}");
    assert!(frame.contains("Tokens out: 25120"), "{frame}");
}

#[test]
fn routed_conflict_resolution_usage_belongs_to_its_displayed_attempt() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("routed", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![dashboard_priced_step(
        "review",
        Some(HarnessKind::FakeCodex),
        "gpt-5.3-codex",
        StepUsageMetrics::default(),
    )];
    metadata.step_executions.clear();
    metadata.record_step_execution_start("review", 1, now);
    let resolver = metadata.record_artifact_execution_start(
        "review_conflict_resolution",
        1,
        Some(HarnessRole::ConflictResolution),
        None,
        Vec::new(),
        now,
    );
    let mut main = recorded_request();
    main.owner = 1;
    main.index = 1;
    main.selection.step = "review".into();
    main.selection.role = Some(HarnessRole::WorkflowReview);
    metadata.step_executions[0].requests.push(main);
    let mut conflict = recorded_request();
    conflict.owner = 1;
    conflict.index = 2;
    conflict.selection.step = "review".into();
    conflict.selection.role = Some(HarnessRole::ConflictResolution);
    conflict.evidence = None;
    metadata.step_executions[0].requests.push(conflict);
    metadata.step_executions[0]
        .transcript_routes
        .push((2, resolver));
    let mut explanation = crate::tui::explain::sample_usage(1, now);
    explanation.usage = StepUsageMetrics {
        tokens_written: 25_000,
        ..Default::default()
    };
    metadata.steps[0]
        .explanation_usage
        .push(explanation.clone());
    metadata.step_executions[1]
        .transcripts
        .push(AuxiliaryTranscript {
            request: TranscriptRequest::Explain {
                number: 1,
                request_id: explanation.request_id,
            },
            status: TranscriptStatus::Completed,
        });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let mut main_audit = dashboard_harness_invocation_audit(
        "review",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        },
    );
    main_audit.role = Some(HarnessRole::WorkflowReview);
    let mut conflict_audit = dashboard_harness_invocation_audit(
        "review_worktree_refresh_conflict_resolution",
        2,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 2_000_000,
            ..Default::default()
        },
    );
    conflict_audit.role = Some(HarnessRole::ConflictResolution);
    let path = crate::artifacts::task_execution_file_path(
        store.root(),
        &store.read_metadata().unwrap().step_executions[0].execution_dir,
        "harness-invocations.json",
    );
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    write_json(&path, &[main_audit, conflict_audit]).unwrap();
    let run = RecentTask {
        metadata: store.read_metadata().unwrap(),
        task_dir: store.root().to_path_buf(),
    };
    let id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    project_fixture_tasks(&mut app);
    let projection = &app.dashboard_task_projections[&id];
    assert_eq!(
        projection.executions[&1].usage.tokens.input.value,
        Some(1_000_000)
    );
    assert_eq!(
        projection.executions[&resolver].usage.tokens.input.value,
        Some(2_000_000)
    );
    assert_eq!(
        projection.executions[&resolver].usage.tokens.output.value,
        Some(25_000)
    );
    let expected = projection.executions[&1].usage.cost.amount().unwrap()
        + projection.executions[&resolver]
            .usage
            .cost
            .amount()
            .unwrap();
    assert!((projection.steps["review"].cost.known_usd - expected).abs() < 1e-9);
    let rows =
        model_execution::history_with_usage(&run.metadata, false, &app.execution_usage_map(id));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].settings[0].step, "Review");
    assert_eq!(rows[0].settings[0].tokens_in, "1.0M");
    assert_eq!(rows[1].settings[0].step, "Conflict resolution");
    assert_eq!(rows[1].settings[0].tokens_in, "2.0M");
    assert_eq!(rows[1].settings[0].tokens_out, "25.0k");
    assert_eq!(rows[1].settings[0].cached, "0");
}

#[test]
fn running_attempt_uses_live_usage_then_authoritative_audit() {
    use crate::acp::live_usage::{InvocationKey, LiveSegment};
    use crate::artifacts::RequestUsageRecord;
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    run.metadata.status = TaskStatus::Running;
    run.metadata.step_mut("plan").unwrap().status = StepStatus::Running;
    run.metadata.step_mut("plan").unwrap().completed_at = None;
    run.metadata.step_executions[0].completed_at = None;
    let mut request = recorded_request();
    request.owner = 1;
    run.metadata.step_executions[0].requests.push(request);
    let id = run.metadata.id;
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    project_fixture_tasks(&mut app);
    let key = InvocationKey {
        task: id,
        step: "plan".into(),
        execution: 1,
        invocation: 1,
    };
    let registration = app.live_acp_usage.register(key, None);
    registration.handle.lock().prompts.insert(
        1,
        vec![LiveSegment {
            model: Some("Gemini 4 Neon".into()),
            input_chars: 160_000,
            output_chars: 40_000,
            ..Default::default()
        }],
    );
    app.refresh_live_costs();
    let live_usage = app.execution_usage_map(id)[&1].clone();
    assert!(
        live_usage.cost_text().starts_with('≈'),
        "{}",
        live_usage.cost_text()
    );
    assert_eq!(live_usage.tokens.input.compact_text(), "≈40.0k");
    assert_eq!(live_usage.tokens.output.compact_text(), "≈10.0k");
    let rows =
        model_execution::history_with_usage(&run.metadata, false, &app.execution_usage_map(id));
    assert!(
        rows[0].settings[0].tokens_in.starts_with("≈40.0k")
            && rows[0].settings[0].tokens_out.starts_with("≈10.0k"),
        "{} / {} / {}",
        rows[0].settings[0].tokens_in,
        rows[0].settings[0].tokens_out,
        rows[0].settings[0].cached
    );
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let _ = render_to_text(&mut app, 160, 30);
    }
    let mut audit = dashboard_harness_invocation_audit(
        "plan",
        1,
        HarnessInvocationStatus::Completed,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_written: 100,
            tokens_cached: 50,
            ..Default::default()
        },
    );
    audit.request_usage = vec![RequestUsageRecord {
        model: Some("gpt-5.3-codex".into()),
        service_tier: Some("standard".into()),
        input_tokens: 1_000_000,
        output_tokens: 100,
        cached_input_tokens: 50,
        cache_write_input_tokens: Some(0),
        ..Default::default()
    }];
    let path = crate::artifacts::task_execution_file_path(
        &run.task_dir,
        &run.metadata.step_executions[0].execution_dir,
        "harness-invocations.json",
    );
    write_json(&path, &[audit]).unwrap();
    project_fixture_tasks(&mut app);
    app.refresh_live_costs();
    let recorded = app.execution_usage_map(id)[&1].clone();
    assert_eq!(recorded.tokens.input.compact_text(), "1.0M");
    assert_eq!(recorded.tokens.output.compact_text(), "100");
    assert!(
        !recorded.cost_text().starts_with('≈'),
        "{}",
        recorded.cost_text()
    );
    drop(registration);
}

#[test]
fn plan_approval_pickers_follow_wrapped_rows_and_recenter() {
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
    run.metadata
        .set_test_graph(WorkflowGraph::new(steps).unwrap());
    run.metadata.serial = true;
    run.metadata.runtime_options = Some(TaskOptions::serial());
    let long_model = "wrapped-long-model-value-for-picker-width-and-wrapping-0123456789";
    let mut models = Vec::new();
    for index in 0..12 {
        models.push(json!({
            "value": format!("plan-model-{index:02}"),
            "efforts": ["low", "medium", "high"]
        }));
    }
    models.push(json!({
        "value": long_model,
        "efforts": ["low", "high"],
        "default_effort": "high"
    }));
    let catalog = serde_json::from_value(json!({"harnesses":{"codex":{"models":models}}})).unwrap();
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    let plan = &mut run.metadata.step_executions[0];
    plan.difficulty = Some(classification(Difficulty::High));
    for step in ["implement", "review"] {
        let mut selection = recorded_request().selection;
        selection.step = step.into();
        if step == "review" {
            selection.harness = HarnessKind::Antigravity;
            selection.model = Some("gemini-4-neon-medium".into());
            selection.effort = Some("medium".into());
        } else {
            selection.harness = HarnessKind::Codex;
            selection.model = Some(long_model.into());
            selection.effort = Some("high".into());
        }
        plan.forecast.push(selection);
    }
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(100)).unwrap();
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.recent_tasks = vec![run];
    project_fixture_tasks(&mut app);
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    let anchor_for = |app: &TuiApp, control: (usize, usize)| {
        let mut rects = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .hits
            .iter()
            .filter(|(_, candidate)| *candidate == control)
            .map(|(rect, _)| *rect);
        let first = rects.next().unwrap_or_else(|| panic!("{control:?} hits"));
        let remaining = rects.collect::<Vec<_>>();
        let fragments = 1 + remaining.len();
        let anchor = remaining.into_iter().fold(first, |anchor, rect| Rect {
            x: anchor.x.min(rect.x),
            y: anchor.y.min(rect.y),
            width: anchor.right().max(rect.right()) - anchor.x.min(rect.x),
            height: anchor.bottom().max(rect.bottom()) - anchor.y.min(rect.y),
        });
        (anchor, fragments)
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        assert!(render_to_text(&mut app, 60, 34).contains("Why this rating?"));
    }
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Right);
    render_to_text(&mut app, 60, 34);
    let (anchor, fragments) = anchor_for(&app, (0, 2));
    assert!(
        fragments > 1,
        "expected wrapped model fragments, got {fragments}"
    );
    key(&mut app, KeyCode::Enter);
    render_to_buffer(&mut app, 60, 34);
    let picker = app.layout.model_picker.expect("plan model picker").area;
    assert_eq!(picker.width, 56);
    assert_eq!(picker.x, anchor.x.min(60u16.saturating_sub(picker.width)));
    assert!(picker.y == anchor.bottom() || picker.bottom() == anchor.y);
    for ch in "zzz".chars() {
        key(&mut app, KeyCode::Char(ch));
        render_to_buffer(&mut app, 60, 34);
        assert_eq!(
            app.layout
                .model_picker
                .expect("plan model picker")
                .area
                .width,
            56,
            "width stays stable while filtering"
        );
    }
    let buffer = render_to_buffer(&mut app, 60, 34);
    assert!(buffer_to_text(&buffer).contains("No matches"));
    key(&mut app, KeyCode::Esc);
    render_to_text(&mut app, 60, 34);
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .model_picker_open()
    );

    // Keyboard navigation reveals the second (Review) forecast row, then
    // mouse activation opens the picker anchored to it.
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Right);
    render_to_text(&mut app, 60, 34);
    let (_, _) = anchor_for(&app, (1, 2));
    let fragment = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .editor
        .hits
        .iter()
        .find(|(_, control)| *control == (1, 2))
        .map(|(rect, _)| *rect)
        .expect("review row model fragment");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        fragment.x,
        fragment.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        fragment.x,
        fragment.y,
    ));
    let buffer = render_to_buffer(&mut app, 60, 34);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .model_picker_open()
    );
    let (review_anchor, _) = anchor_for(&app, (1, 2));
    let picker = app.layout.model_picker.expect("review row picker").area;
    assert_eq!(
        picker.x,
        review_anchor.x.min(60u16.saturating_sub(picker.width))
    );
    assert!(picker.y == review_anchor.bottom() || picker.bottom() == review_anchor.y);
    assert!(
        buffer[(fragment.x, fragment.y)]
            .modifier
            .contains(Modifier::REVERSED),
        "focused review row control is reversed"
    );
    for ch in "neon".chars() {
        key(&mut app, KeyCode::Char(ch));
    }
    let buffer = render_to_buffer(&mut app, 60, 34);
    assert!(buffer_to_text(&buffer).contains("Model  neon"));

    // When the focused control disappears, keep query/selection and center;
    // restore anchoring when it reappears.
    let palette = app.palette;
    let icon_mode = app.icon_mode;
    let state = app.user_question_state.as_mut().unwrap();
    state.plan_reading.editor.hits.clear();
    let backend = TestBackend::new(60, 34);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut rendered_picker = None;
    terminal
        .draw(|frame| {
            let area = frame.area();
            rendered_picker = state
                .plan_reading
                .editor
                .render_picker(frame, area, palette, icon_mode);
        })
        .unwrap();
    let centered = rendered_picker.expect("centered plan picker").area;
    assert_eq!(centered.x, (60u16.saturating_sub(centered.width)) / 2);
    assert_eq!(centered.y, (34u16.saturating_sub(centered.height)) / 2);
    let centered_text = buffer_to_text(terminal.backend().buffer());
    assert!(centered_text.contains("Model  neon"), "{centered_text}");
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .hits
            .len(),
        0
    );
    let buffer = render_to_buffer(&mut app, 60, 34);
    let restored_anchor = anchor_for(&app, (1, 2)).0;
    let restored = app.layout.model_picker.expect("restored plan picker").area;
    assert_eq!(
        restored.x,
        restored_anchor.x.min(60u16.saturating_sub(restored.width))
    );
    assert!(restored.y == restored_anchor.bottom() || restored.bottom() == restored_anchor.y);
    assert!(buffer_to_text(&buffer).contains("Model  neon"));

    // Clicking another control dismisses the picker without opening another.
    let other = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .editor
        .hits
        .iter()
        .find(|(_, control)| *control == (1, 1))
        .map(|(rect, _)| *rect)
        .expect("provider control fragment");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        other.x,
        other.y,
    ));
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .editor
            .model_picker_open()
    );
    render_to_text(&mut app, 60, 34);
    assert!(app.layout.model_picker.is_none());
}
