use super::*;
use crate::artifacts::{Difficulty, PlanClassification};
use crate::tui::model_execution;
use crate::workflows::types::HarnessRole;

fn classification(rating: Difficulty) -> PlanClassification {
    PlanClassification::Classified {
        difficulty: rating,
        reason: "Several subsystems.\nTest recovery carefully.".into(),
    }
}

fn xhigh_classification(score: u8) -> PlanClassification {
    let (implementation_complexity, verification_difficulty) = match score {
        9 => (1, 2),
        10 => (2, 2),
        _ => panic!("expected an xHigh score"),
    };
    crate::artifacts::Assessment::parse(&serde_json::json!({
        "difficulty": score,
        "architectural_interactions": 3,
        "implementation_complexity": implementation_complexity,
        "defect_risk": 2,
        "verification_difficulty": verification_difficulty,
        "material_risks": [],
        "reason": "Several subsystems. Test recovery carefully."
    }))
    .unwrap()
}

fn click_title(app: &mut TuiApp, area: Rect, label: &str) {
    let x = area.right() - 1 - label.chars().count() as u16;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, area.y));
}

const FORECAST_MARKDOWN: &str = "| Step | Provider | Model | Effort | Profile |\n|---|---|---|---|---|\n| Implement | Codex | Astra 6.3 | High | Medium |";

fn assert_forecast(buffer: &Buffer, color: Color, stacked: bool) {
    let header = "Step       Provider  Model      Effort  Profile";
    let row = "Implement  Codex     Astra 6.3  High    Medium";
    let first = if stacked { "Step: Implement" } else { header };
    let (x, y) =
        text_position(buffer, first).unwrap_or_else(|| panic!("{}", buffer_to_text(buffer)));
    let check = |y, text: &str, bold: usize| {
        assert_eq!(buffer_row_text(buffer, y, x, text.len() as u16), text);
        for (i, c) in text.char_indices() {
            if c != ' ' {
                let cell = &buffer[(x + i as u16, y)];
                assert_eq!(cell.fg, color);
                assert_eq!(cell.modifier.contains(Modifier::BOLD), i < bold, "{text}");
            }
        }
    };
    if stacked {
        for (i, field) in [
            "Step: Implement",
            "Provider: Codex",
            "Model: Astra 6.3",
            "Effort: High",
            "Profile: Medium",
        ]
        .into_iter()
        .enumerate()
        {
            check(y + i as u16, field, field.find(':').unwrap() + 1);
        }
    } else {
        check(y, header, header.len());
        check(y + 1, row, 0);
    }
}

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
                    assert_eq!(text.contains("Why this rating?"), expanded);
                    assert_eq!(text.contains("Several subsystems."), expanded);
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
    for _ in 0..2 {
        let frame = render_to_text(&mut app, 130, 46);
        assert!(frame.contains("Original forecast"), "{frame}");
    }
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
    for (model, expected) in [("no-default", "medium"), ("explicit-default", "high")] {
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
        assert_eq!(tab.link_task.as_ref().unwrap().0, run.metadata.id);
        app.close_active_tab();
    }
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
        let popup = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .hit
            .as_ref()
            .unwrap()
            .dialog_area;
        click_title(&mut app, popup, "Medium");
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
fn git_preview_dialog_uses_commit_message_title_and_formatted_body() {
    for (message, expected_body) in [
        (
            json!({"subject": "Fix issue", "body": "Details\nSecond line"}),
            "Fix issue\n\nDetails\nSecond line",
        ),
        (json!({"subject": "Fix issue", "body": null}), "Fix issue"),
    ] {
        let (_temp, root) = temp_root();
        let (run, _) =
            single_artifact_recent_task(&root, "git", "output.json", &message.to_string());
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.show_step_preview(CompletionResultDialog::for_step(
            &run,
            "git",
            Some(&run.metadata.step_executions[0]),
            None,
        ));

        let buffer = render_to_buffer(&mut app, 120, 30);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Git Commit Message"), "{text}");
        assert!(text.contains("Fix issue"), "{text}");
        assert!(!text.contains('{'), "{text}");
        assert!(!text.contains("}"), "{text}");
        assert!(!text.contains("\"subject\""), "{text}");
        assert!(!text.contains("\"body\""), "{text}");
        let body_area = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .expect("preview body")
            .text_area;
        let (x, y) = text_position_in_area(&buffer, body_area, "Fix issue").expect("subject");
        assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
        if message["body"].is_string() {
            let (body_x, body_y) =
                text_position_in_area(&buffer, body_area, "Details").expect("body");
            assert!(!buffer[(body_x, body_y)].modifier.contains(Modifier::BOLD));
            assert_eq!(body_y, y + 2);
        }

        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        assert_eq!(take_test_clipboard_text().as_deref(), Some(expected_body));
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
    app.set_shared_composer_expanded(true);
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
        assert!(
            text.contains("Review") && !text.contains("Review #1"),
            "{text}"
        );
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
fn review_request_evidence() {
    let mut request = recorded_request();
    let label = |r: &crate::artifacts::ModelRequest| {
        model_execution::request_label(r, None, IconMode::Ascii)
    };
    assert!(label(&request).ends_with(" / Medium !"));
    let evidence = request.evidence.as_mut().unwrap();
    evidence.model = None;
    evidence.effort = None;
    assert!(label(&request).ends_with(" / High"));
    assert!(!label(&request).contains("Unconfirmed"));
    request.evidence.as_mut().unwrap().managed = true;
    assert!(label(&request).ends_with(" / Provider managed"));
    request.evidence = None;
    assert!(label(&request).ends_with(" / High"));
}

fn recorded_request() -> crate::artifacts::ModelRequest {
    use crate::artifacts::{
        HarnessInvocationStatus, ModelRequest, ModelSelection, SelectionEvidence,
        SelectionOrigin::Profile,
    };
    ModelRequest {
        owner: 1,
        index: 1,
        status: HarnessInvocationStatus::Completed,
        selection: ModelSelection {
            disabled: false,
            step: "plan".into(),
            role: Some(HarnessRole::WorkflowPlan),
            plan: None,
            difficulty: None,
            manual: false,
            harness: HarnessKind::Codex,
            model: Some("gpt-6.3-astra".into()),
            effort: Some("high".into()),
            provider_origin: Profile,
            model_origin: Profile,
            effort_origin: Profile,
            fallback: None,
            rework: None,
        },
        evidence: Some(SelectionEvidence {
            provider: Some(crate::workflows::types::HarnessKind::Codex),
            model: Some("GPT 6.3 Astra".into()),
            effort: Some("medium".into()),
            backend: Some("openai".into()),
            thread_default: Some("thread-model".into()),
            ..Default::default()
        }),
    }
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
fn step_history_preview_scroll_selection_and_copy_without_io() {
    for archived in [false, true] {
        for (step, title, role, result, expected) in [
            (
                "implement",
                "Implement",
                HarnessRole::WorkflowImplement,
                json!({"summary":"Latest", "validation_summary":"Checked", "changed_files":[]}),
                "Summary",
            ),
            (
                "review",
                "Review",
                HarnessRole::WorkflowReview,
                json!({"blockers":[]}),
                "No findings.",
            ),
        ] {
            let (_temp, root) = temp_root();
            let (mut app, tx, logs) = test_app_with_channels(root.clone());
            let (mut run, _) = single_artifact_recent_task(&root, step, "output.json", "old");
            let now = OffsetDateTime::now_utc();
            run.metadata.record_step_execution_start("plan", 1, now);
            run.metadata.record_step_execution_start(step, 2, now);
            run.metadata.record_step_execution_start(step, 3, now);
            run.metadata.steps[0].retry_state.rework = Some(crate::artifacts::ReworkOrigin {
                trigger: if step == "implement" {
                    crate::artifacts::ReworkTrigger::Review
                } else {
                    crate::artifacts::ReworkTrigger::Tests
                },
                execution: 42,
            });
            let attempts = &mut run.metadata.step_executions;
            let mut request = recorded_request();
            request.selection.step = step.into();
            request.selection.role = Some(role);
            request.owner = 2;
            attempts[1].transcript_routes.push((1, 3));
            attempts[1].requests.push(request.clone());
            request.owner = 3;
            request.index = 2;
            request.selection.effort = Some("low".into());
            request.evidence = None;
            attempts[2].requests.push(request.clone());
            request.owner = 4;
            request.index = 1;
            request.selection.effort = Some("high".into());
            request.selection.manual = true;
            if step == "implement" {
                request.selection.rework = Some(Box::new(crate::artifacts::ReviewEffortDecision {
                    review_step: "review".into(),
                    index: 1,
                    mode: crate::harness_config::ReviewReworkEffort::Adaptive,
                    harness: HarnessKind::Codex,
                    model: request.selection.model.clone(),
                    baseline: Some("low".into()),
                    requested: request.selection.effort.clone(),
                    manual: false,
                    escalation_from: None,
                    increased: true,
                    reason: "Persistent High".into(),
                    highs: Vec::new(),
                }));
            }
            attempts[3].requests.push(request);
            let path = run
                .task_dir
                .join(&attempts[3].execution_dir)
                .join("output.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, result.to_string()).unwrap();
            let relative = format!("{}/output.json", attempts[3].execution_dir);
            attempts[3].artifact_paths.push(relative.clone());
            run.metadata.steps[0].artifact = Some(relative.clone());
            let card = TaskCardSelection::Recent(run.metadata.id);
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
            click_step(&mut app, scope, card);
            let _guard = crate::tui::guarded_fs::forbid_io();
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 140, 48);
                let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
                let text = buffer_area_text(&buffer, hit.text_area);
                assert!(text.starts_with("Step"), "{text}");
                assert!(!text.contains("[M]") && !text.contains("Plan #"));
                let lines: Vec<_> = text.lines().collect();
                let index = lines.iter().position(|l| l.contains(expected)).unwrap();
                assert!(lines[index - 1].trim().is_empty());
                assert!(!lines[index - 2].trim().is_empty());
            }
            let area = app
                .layout
                .completion_result_body_hit
                .as_ref()
                .unwrap()
                .text_area;
            // The provider moves from a grid cell to a labeled line on resize.
            let buffer = render_to_buffer(&mut app, 140, 48);
            let (x, y) = (area.y..area.bottom())
                .find_map(|y| {
                    let row = buffer_row_text(&buffer, y, area.x, area.width);
                    let byte = row.find("Codex")?;
                    let column = unicode_width::UnicodeWidthStr::width(&row[..byte]);
                    Some((area.x + column as u16, y))
                })
                .unwrap();
            for (kind, column) in [
                (MouseEventKind::Down(MouseButton::Left), x),
                (MouseEventKind::Drag(MouseButton::Left), x + 4),
                (MouseEventKind::Up(MouseButton::Left), x + 4),
            ] {
                app.handle_mouse_event(mouse(kind, column, y));
            }
            let frame = render_to_text(&mut app, 32, 18);
            assert!(
                frame.contains("Provider:")
                    && frame.contains("Model:")
                    && frame.contains("Effort:"),
                "{frame}"
            );
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            assert_eq!(take_test_clipboard_text().unwrap(), "Codex");
            app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
            render_to_text(&mut app, 140, 48);
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            let copied = take_test_clipboard_text().unwrap();
            let (table, body) = copied.split_once("\n\n").unwrap();
            assert!(table.starts_with(
                "| Step | Status | Cost | In | Out | Cached | Provider | Model | Effort | Confirmed | Notes |"
            ));
            assert_eq!(table.lines().count(), 5);
            for (i, row) in table.lines().skip(2).enumerate() {
                assert!(row.starts_with(&format!("| {title} #{} |", i + 1)), "{row}");
            }
            assert!(
                table.contains("High")
                    && table.contains("gpt-6.3-astra")
                    && table.contains("Low (req)"),
                "{table}"
            );
            assert!(table.contains("<br>"), "{table}");
            if step == "implement" {
                assert!(table.contains("Review repair (repeated High finding)"));
            }
            assert!(table.contains("gpt-6.3-astra") && !table.contains("Manually selected"));
            assert!(
                table.contains("Low (req)") && table.contains("effort ↑"),
                "{table}"
            );
            assert!(
                !table.contains("Changed:") && !table.contains("Request changed:"),
                "{table}"
            );
            assert!(!table.contains("(execution "), "{table}");
            if step == "implement" {
                assert!(
                    table.contains("Review repair (repeated High finding) · effort ↑"),
                    "{table}"
                );
            }
            assert!(!body.starts_with('\n') && body.contains(expected), "{body}");
            render_to_text(&mut app, 32, 18);
            let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
            app.handle_mouse_event(mouse(
                MouseEventKind::ScrollDown,
                hit.text_area.x,
                hit.text_area.y,
            ));
            assert!(app.pending_completion_result_dialog().unwrap().body_scroll > 0);
            app.handle_completion_result_dialog_key(KeyEvent::new(
                KeyCode::End,
                KeyModifiers::NONE,
            ));
            let frame = render_to_text(&mut app, 32, 18);
            assert!(frame.contains(expected), "{frame}");
            assert!(!frame.contains("(execution "), "{frame}");
            assert!(app.pending_completion_result_dialog().unwrap().body_scroll > 0);
            assert_eq!(app.layout.completion_result_button_hits.len(), 2);
            drop(_guard);
            for key in [KeyCode::Right, KeyCode::Left, KeyCode::Enter] {
                app.handle_completion_result_dialog_key(KeyEvent::new(key, KeyModifiers::NONE));
            }
            let tab = app.active_tab_id().unwrap();
            let state = app.task_output_state_for_tab(tab).unwrap();
            assert!(
                matches!(&state.entries[state.selected_output], TaskOutputEntry::File {path, ..} if path == &relative)
            );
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
        for width in [220, 220] {
            let buffer = render_to_buffer(&mut app, width, 40);
            let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
            assert_eq!(hit.dialog_area.width, 131);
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
fn ask_completion_preview_cold_warm_copy_and_history_without_io() {
    for archived in [false, true] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        let (mut run, _) =
            single_artifact_recent_task(&root, "ask", "output.md", "Original result");
        let card = TaskCardSelection::Recent(run.metadata.id);
        let mut request = recorded_request();
        request.selection.step = "ask".into();
        request.selection.role = Some(HarnessRole::WorkflowAsk);
        run.metadata.step_executions[0]
            .requests
            .push(request.clone());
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
        app.recent_tasks = vec![run.clone()];
        click_step(&mut app, scope, card);
        {
            let _guard = crate::tui::guarded_fs::forbid_io();
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 120, 38);
                let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
                let dialog = buffer_area_text(&buffer, hit.dialog_area);
                let body = buffer_area_text(&buffer, hit.text_area);
                assert!(body.starts_with("Original result"), "{body}");
                assert!(!dialog.contains("[M]"), "{dialog}");
                assert!(!dialog.contains("Model details"), "{dialog}");
                assert!(
                    !dialog.contains("Codex / Astra 6.3 / Medium")
                        && !dialog.contains(if archived { "Medium !" } else { "Medium ⚠" }),
                    "{dialog}"
                );
                assert_eq!(app.layout.completion_result_button_hits.len(), 2);
                app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
                app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
                let copied = take_test_clipboard_text().unwrap();
                assert_eq!(copied.trim(), "Original result", "{copied}");
            }
        }
        request.index = 2;
        request.selection.effort = Some("low".into());
        run.metadata.step_executions[0]
            .requests
            .push(request.clone());
        let now = OffsetDateTime::now_utc();
        run.metadata.record_step_execution_start("review", 1, now);
        run.metadata.record_step_execution_start("ask", 2, now);
        request.owner = 3;
        request.index = 1;
        request.selection.effort = Some("high".into());
        request.evidence = None;
        run.metadata.step_executions[2].requests.push(request);
        let entries = task_output_entries(&run, &BTreeSet::from(["history".into()]));
        assert!(matches!(entries.first(), Some(TaskOutputEntry::History)));
        assert_eq!(
            entries.len(),
            task_output_entries(&run, &BTreeSet::new()).len()
        );
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let rows = model_execution::history(&run.metadata, false);
            assert_eq!(rows[0].settings.len(), 2);
            assert_eq!(rows[1].settings[0].confirmed, "—");
            assert_eq!(rows[2].settings[0].notes, "effort ↑");
            assert!(!rows[2].settings[0].notes.contains("Changed:"));
        }
    }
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

fn history_view(app: &TuiApp) -> &TaskOutputViewState {
    let Some(MainTabKind::Task(task)) = active_tab_kind(app) else {
        panic!()
    };
    &task.output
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
    assert!(model_execution::selection_details(&run.metadata, plan).contains("Classification: 1"));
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

fn tests_preview(root: &Utf8Path, result: serde_json::Value) -> CompletionResultDialog {
    let (mut run, _) =
        single_artifact_recent_task(root, "verify", "output.json", &result.to_string());
    attach_run_tests_step(root, &mut run, "verify");
    CompletionResultDialog::for_step(
        &run,
        "verify",
        run.metadata.latest_step_execution("verify"),
        Some(TaskCardDialogOwner {
            scope: TaskDetailHitScope::Dashboard,
            selection: TaskCardSelection::Recent(run.metadata.id),
        }),
    )
}

#[test]
fn tests_preview_sizes_to_buttons_unicode_and_unavailable_text_without_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let result = json!({"passed": true, "summary": "OK", "commands": []});
    let short = tests_preview(&root, result);
    let wide = tests_preview(
        &root,
        json!({"passed":true,"summary":format!("OK\n{}", "界".repeat(30)),"commands":[]}),
    );
    let missing = tests_preview(&root, json!({}));
    let CompletionResult::Tests(TestsDialogResult::Unavailable(message)) = &missing.result else {
        panic!("missing custom Tests result lost its type");
    };
    let missing_width = message.len() as u16 + 6;
    let _guard = crate::tui::guarded_fs::forbid_io();
    for (dialog, width, height) in [(short, 36, 8), (wide, 66, 9), (missing, missing_width, 7)] {
        app.show_step_preview(dialog);
        for _ in 0..2 {
            let text = render_to_text(&mut app, 220, 36);
            let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
            let popup = hit.dialog_area;
            assert_eq!((popup.width, popup.height), (width, height));
            assert!(text.contains("[ View Artifacts ]   [ Close ]"), "{text}");
        }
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
fn tests_preview_command_reflows_scrolls_and_copies_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let mut result = failed_tests_result();
    let arg = "x".repeat(128);
    result["commands"][1]["command"] = json!(["cargo", arg]);
    app.show_step_preview(tests_preview(&root, result));
    let command = format!("Failed (exit 1)  cargo {arg}");
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 200, 36);
        let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
        assert_eq!(hit.dialog_area.width, command.len() as u16 + 6);
        assert_eq!(hit.row_count, 4);
        assert!(text.contains(&command), "{text}");
        render_to_text(&mut app, 150, 36);
        let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
        assert_eq!(hit.dialog_area.width, 135);
        assert!(hit.row_count > 4);
        render_to_text(&mut app, 42, 12);
        let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
        assert_eq!(hit.dialog_area.width, 42);
        assert!(hit.row_count > 4 && hit.max_scroll > 0);
        app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert!(app.pending_completion_result_dialog().unwrap().body_scroll > 0);
        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        assert!(take_test_clipboard_text().unwrap().contains(&command));
    }
}

#[test]
fn tests_preview_prefers_visible_content_then_fewer_wraps_and_requires_five_rows() {
    let (_temp, root) = temp_root();
    let app = test_app(root.clone());
    let mut dialog = tests_preview(
        &root,
        json!({"passed":true,"summary":"x".repeat(70),"commands":[]}),
    );
    let _guard = crate::tui::guarded_fs::forbid_io();
    let render = |dialog: &mut CompletionResultDialog, card_area| {
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        let mut hits = CompletionResultDialogHits::default();
        terminal
            .draw(|frame| {
                hits = render_completion_result_dialog(
                    frame,
                    frame.area(),
                    dialog,
                    CompletionResultDialogRenderOptions {
                        focused_button: CompletionResultDialogButton::Close,
                        reading: &mut DialogReading::default(),
                        selection: None,
                        palette: app.palette,
                        icon_mode: app.icon_mode,
                        anchor: Some(DialogAnchor {
                            card_area,
                            task_card: true,
                            connector_style: Default::default(),
                            ownership_arrow: false,
                        }),
                    },
                );
            })
            .unwrap();
        hits.body.unwrap()
    };
    let card = Rect::new(50, 13, 20, 4);
    let hit = render(&mut dialog, card);
    assert_eq!(hit.dialog_area.width, 76);
    assert_eq!(hit.row_count, 2);
    assert!(hit.dialog_area.bottom() == 11 || hit.dialog_area.y == 19);

    dialog.result = CompletionResult::Tests(TestsDialogResult::Unavailable("line\n".repeat(20)));
    let side = render(&mut dialog, card);
    assert!(side.dialog_area.right() == 48 || side.dialog_area.x == 72);
    assert_eq!(side.max_scroll, 0);
    let above = render(&mut dialog, Rect::new(20, 13, 80, 10));
    assert_eq!(above.viewport_height, 5);
    assert_eq!(above.dialog_area.bottom(), 11);
    let centered = render(&mut dialog, Rect::new(20, 12, 80, 10));
    assert_eq!(centered.dialog_area, Rect::new(42, 2, 36, 26));
}

fn failed_tests_result() -> serde_json::Value {
    json!({
        "passed": false,
        "summary": "workflow tests failed",
        "commands": [
            {
                "command": ["cargo", "fmt", "--check"],
                "status_code": 0,
                "success": true,
                "stdout": "hidden fmt stdout",
                "stderr": "hidden fmt stderr"
            },
            {
                "command": ["cargo", "test"],
                "status_code": 1,
                "success": false,
                "stdout": "hidden test stdout",
                "stderr": "hidden test stderr"
            }
        ]
    })
}

fn attach_run_tests_step(root: &Utf8Path, run: &mut RecentTask, step_id: &str) {
    let step = Step::tool::<RunTestsResult>(
        step_id,
        ToolSpec::RunTests {
            commands: Vec::new(),
        },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    run.metadata
        .set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    let store = ArtifactStore::find_from(root, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    run.metadata = store.read_metadata().unwrap();
}

fn waiting_tests_checkpoint_task(root: &Utf8Path, step_id: &str) -> RecentTask {
    let prompt = "Workflow tests failed. Continue to accept the failed tests artifact, retry/rework, or stop the task.";
    let mut run = waiting_question_task_with_id(
        root,
        None,
        "checkpoint",
        step_id,
        prompt,
        UserQuestionPresentation::Checkpoint {
            step: step_id.to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    attach_run_tests_step(root, &mut run, step_id);
    write_json(step_artifact_path(&run, step_id), &failed_tests_result()).unwrap();
    run
}

fn assert_structured_tests_checkpoint(text: &str, title: &str) {
    assert!(text.contains(title), "{text}");
    assert!(!text.contains("Workflow Checkpoint"), "{text}");
    assert!(text.contains("Failed"), "{text}");
    assert!(text.contains("workflow tests failed"), "{text}");
    assert!(text.contains("Passed (exit 0)"), "{text}");
    assert!(text.contains("cargo fmt --check"), "{text}");
    assert!(text.contains("Failed (exit 1)"), "{text}");
    assert!(text.contains("cargo test"), "{text}");
    assert!(!text.contains("\"passed\""), "{text}");
    assert!(!text.contains("\"summary\""), "{text}");
    assert!(!text.contains("hidden fmt stdout"), "{text}");
    assert!(!text.contains("hidden test stderr"), "{text}");
    assert!(text.contains("[ Continue ]"), "{text}");
    assert!(text.contains("[ Retry ]"), "{text}");
    assert!(text.contains("[ Stop ]"), "{text}");
}

#[test]
fn waiting_failed_tests_checkpoint_renders_structured_tests_dialog() {
    let (_temp, root) = temp_root();
    let run = waiting_tests_checkpoint_task(&root, "tests");
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 120, 34);
        assert_structured_tests_checkpoint(&text, "Tests");
        let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        assert_eq!((popup.width, popup.height), (39, 10));
    }
    for button in [
        ApprovalButton::Continue,
        ApprovalButton::Retry,
        ApprovalButton::Block,
    ] {
        let area = approval_button_hit(&app, button).area;
        let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
        assert!(area.width > 0);
        assert_eq!(area.intersection(popup), area);
    }
}

#[test]
fn automatic_tests_rework_limit_notice_survives_reopen_and_renders_without_io() {
    let (_temp, root) = temp_root();
    let run = waiting_tests_checkpoint_task(&root, "tests");
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let notice = crate::task_tests::AUTOMATIC_TEST_REWORK_PAUSED_NOTICE;
    let question_path = store.question_path("tests");
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    let base = question["question"].as_str().unwrap().to_owned();
    question["question"] = json!(format!(
        "{base}\n\n{notice}\n\nDelivery will rerun `cargo test`."
    ));
    write_json(&question_path, &question).unwrap();

    let mut dimensions = None;
    for _ in 0..2 {
        let (mut app, _tx, _logs) = test_app_with_channels(root.clone());
        app.max_active_tasks = 0;
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 34);
            assert_structured_tests_checkpoint(&text, "Tests");
            assert!(text.contains(notice), "{text}");
            let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
            assert!(popup.width > 39, "{popup:?}");
            assert!(popup.height > 10, "{popup:?}");
            match dimensions {
                Some(expected) => assert_eq!((popup.width, popup.height), expected),
                None => dimensions = Some((popup.width, popup.height)),
            }
            for button in [
                ApprovalButton::Continue,
                ApprovalButton::Retry,
                ApprovalButton::Block,
            ] {
                let area = approval_button_hit(&app, button).area;
                assert!(area.width > 0);
                assert_eq!(area.intersection(popup), area);
            }
        }
    }

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 120, 34);
    assert!(text.contains(notice), "{text}");
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            continue_hit.area.x,
            continue_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(!store.question_path("tests").exists());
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
fn restored_blocked_tests_checkpoint_without_question_payload_matches_waiting_dialog() {
    let (_temp, root) = temp_root();
    let run = reworkable_tests_blocked_task(&root);
    write_json(step_artifact_path(&run, "tests"), &failed_tests_result()).unwrap();
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    store.remove_question("tests").unwrap();
    let run = RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    };
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.recent_tasks = vec![run.clone()];
    let selection = TaskCardSelection::Recent(run.metadata.id);
    app.selected_task_card = Some(selection);
    click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
    assert_structured_tests_checkpoint(&render_to_text(&mut app, 120, 34), "Tests");
    let popup = app.layout.approval_body_hit.as_ref().unwrap().dialog_area;
    assert_eq!(popup.width, 39);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());
    click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
    assert_structured_tests_checkpoint(&render_to_text(&mut app, 120, 34), "Tests");
}

#[test]
fn custom_run_tests_step_uses_display_name_in_preview_and_checkpoint() {
    let (_preview_temp, preview_root) = temp_root();
    let (mut preview_run, _) = single_artifact_recent_task(
        &preview_root,
        "verify",
        "output.json",
        &failed_tests_result().to_string(),
    );
    attach_run_tests_step(&preview_root, &mut preview_run, "verify");
    let execution = preview_run
        .metadata
        .latest_step_execution("verify")
        .unwrap()
        .clone();
    let (mut preview_app, _, _) = test_app_with_channels(preview_root);
    preview_app.show_step_preview(CompletionResultDialog::for_step(
        &preview_run,
        "verify",
        Some(&execution),
        None,
    ));
    let preview_text = render_to_text(&mut preview_app, 120, 34);
    assert!(preview_text.contains("verify"), "{preview_text}");
    assert!(!preview_text.contains("Tests"), "{preview_text}");
    assert!(preview_text.contains("Failed (exit 1)"), "{preview_text}");
    assert!(preview_text.contains("[ Close ]"), "{preview_text}");

    let (_checkpoint_temp, checkpoint_root) = temp_root();
    let checkpoint_run = waiting_tests_checkpoint_task(&checkpoint_root, "verify");
    let (mut checkpoint_app, _, _) = test_app_with_channels(checkpoint_root);
    checkpoint_app.selected_task_card = Some(TaskCardSelection::Recent(checkpoint_run.metadata.id));
    let checkpoint_text = render_to_text(&mut checkpoint_app, 120, 34);
    assert_structured_tests_checkpoint(&checkpoint_text, "verify");
    assert!(!checkpoint_text.contains("Tests"), "{checkpoint_text}");
}

#[test]
fn unavailable_tests_checkpoint_shows_result_unavailable_instead_of_raw_json() {
    for (name, content) in [("invalid", Some("{ malformed")), ("missing", None)] {
        let (_temp, root) = temp_root();
        let run = waiting_tests_checkpoint_task(&root, "tests");
        let (mut app, _, _) = test_app_with_channels(root.clone());
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        let path = step_artifact_path(&run, "tests");
        if let Some(content) = content {
            fs::write(&path, content).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        project_fixture_tasks(&mut app);
        let text = render_to_text(&mut app, 120, 34);
        assert!(text.contains("Tests"), "{name}: {text}");
        assert!(text.contains("Result unavailable."), "{name}: {text}");
        assert!(!text.contains("Workflow Checkpoint"), "{name}: {text}");
        assert!(!text.contains("\"passed\""), "{name}: {text}");
        assert!(text.contains("[ Continue ]"), "{name}: {text}");
        assert!(text.contains("[ Retry ]"), "{name}: {text}");
        assert!(text.contains("[ Stop ]"), "{name}: {text}");
        drop(app);

        let preview = CompletionResultDialog::for_step(
            &run,
            "tests",
            run.metadata.latest_step_execution("tests"),
            None,
        );
        let (mut preview_app, _, _) = test_app_with_channels(root);
        preview_app.show_step_preview(preview);
        let preview_text = render_to_text(&mut preview_app, 120, 34);
        assert!(
            preview_text.contains("Result unavailable."),
            "{name}: {preview_text}"
        );
        assert!(
            !preview_text.contains("\"passed\""),
            "{name}: {preview_text}"
        );
    }
}

fn waiting_reworkable_tests_checkpoint(root: &Utf8Path) -> (RecentTask, ArtifactStore) {
    let run = reworkable_tests_blocked_task(root);
    let store = ArtifactStore::find_from(root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::WaitingForUser;
    metadata.step_mut("tests").unwrap().status = StepStatus::WaitingForUser;
    metadata.step_mut("tests").unwrap().error = None;
    store.replace_metadata(&metadata).unwrap();
    let metadata = store.read_metadata().unwrap();
    (
        RecentTask {
            task_dir: store.root().to_path_buf(),
            metadata,
        },
        store,
    )
}

#[test]
fn structured_tests_checkpoint_continue_retry_and_stop_keep_action_paths() {
    let (_continue_temp, continue_root) = temp_root();
    let (continue_run, continue_store) = waiting_reworkable_tests_checkpoint(&continue_root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_run.metadata.id));
    let initial = render_to_text(&mut app, 120, 34);
    assert!(initial.contains("Tests"), "{initial}");
    assert!(!initial.contains("Workflow Checkpoint"), "{initial}");
    assert!(initial.contains("Failed (exit 1)"), "{initial}");
    assert!(initial.contains("cargo fmt --check"), "{initial}");
    assert!(!initial.contains("fmt stdout"), "{initial}");
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            continue_hit.area.x,
            continue_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = continue_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(!continue_store.question_path("tests").exists());

    let (_retry_temp, retry_root) = temp_root();
    let (retry_run, retry_store) = waiting_reworkable_tests_checkpoint(&retry_root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(retry_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(retry_run.metadata.id));
    render_to_buffer(&mut app, 120, 34);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "fix tests".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let reworks = retry_store.test_reworks_for_step("tests").unwrap();
    assert_eq!(reworks.len(), 1);
    assert!(!reworks[0].automatic);
    assert_eq!(reworks[0].feedback, "fix tests");
    assert!(!retry_store.question_path("tests").exists());

    let (_stop_temp, stop_root) = temp_root();
    let (stop_run, stop_store) = waiting_reworkable_tests_checkpoint(&stop_root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(stop_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(stop_run.metadata.id));
    render_to_buffer(&mut app, 120, 34);
    let stop = approval_button_hit(&app, ApprovalButton::Block);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            stop.area.x,
            stop.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = stop_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(metadata.step("tests").unwrap().status, StepStatus::Blocked);
    assert!(!stop_store.question_path("tests").exists());
}

fn review_preview_task(
    root: &Utf8Path,
    minimum: crate::workflows::types::ReviewMinimum,
    blockers: serde_json::Value,
) -> RecentTask {
    let (mut run, _) = single_artifact_recent_task(
        root,
        "review",
        "output.json",
        &json!({ "blockers": blockers }).to_string(),
    );
    run.metadata
        .runtime_options
        .get_or_insert_default()
        .review_minimum = minimum;
    run
}

#[test]
fn review_preview_verdict_titles_style_and_bodies_without_io() {
    use crate::workflows::types::ReviewMinimum;
    for (blocking, blockers, expected_title, expected_body) in [
        (
            true,
            json!([
                {"impact": "high", "issue": "data loss"},
                {"impact": "low", "issue": "typo"}
            ]),
            "! Review found blocking issues · Minimum High",
            vec!["[HIGH] data loss", "", "[LOW] typo"],
        ),
        (
            false,
            json!([{"impact": "medium", "issue": "optional finding"}]),
            "✓ Review passed · Minimum High",
            vec!["[MEDIUM] optional finding"],
        ),
    ] {
        for theme in crate::tui::config::THEME_INFOS {
            let (_temp, root) = temp_root();
            let run = review_preview_task(&root, ReviewMinimum::High, blockers.clone());
            let (mut app, _tx, _logs) = test_app_with_channels(root);
            app.palette = (theme.palette)();
            let expected_color = if blocking {
                app.palette.error
            } else {
                app.palette.success
            };
            app.show_step_preview(CompletionResultDialog::for_step(
                &run,
                "review",
                Some(&run.metadata.step_executions[0]),
                None,
            ));
            let _guard = crate::tui::guarded_fs::forbid_io();
            for _ in 0..2 {
                let buffer = render_to_buffer(&mut app, 120, 30);
                let hit = app
                    .layout
                    .completion_result_body_hit
                    .as_ref()
                    .unwrap()
                    .clone();
                let x = hit.dialog_area.x.saturating_add(1);
                let y = hit.dialog_area.y;
                let width = UnicodeWidthStr::width(expected_title);
                assert_eq!(buffer_row_text(&buffer, y, x, width as u16), expected_title);
                for (offset, symbol) in expected_title.chars().enumerate() {
                    let cell = &buffer[(x.saturating_add(offset as u16), y)];
                    assert_eq!(cell.symbol(), symbol.to_string());
                    assert_eq!(cell.fg, expected_color);
                    assert!(cell.modifier.contains(Modifier::BOLD));
                }
                let left = &buffer[(hit.dialog_area.x, y)];
                let right = &buffer[(hit.dialog_area.right().saturating_sub(1), y)];
                assert_eq!(left.fg, app.palette.border);
                assert_eq!(right.fg, app.palette.border);
                assert!(!left.modifier.contains(Modifier::BOLD));
                let body = buffer_area_text(&buffer, hit.text_area);
                let lines = body.lines().map(str::trim_end).collect::<Vec<_>>();
                assert_eq!(&lines[..expected_body.len()], expected_body.as_slice());
                for (offset, line) in expected_body.iter().enumerate() {
                    let Some((label, issue)) = line.split_once(' ') else {
                        continue;
                    };
                    let color = match label {
                        "[HIGH]" => app.palette.error,
                        "[MEDIUM]" => app.palette.warning,
                        "[LOW]" => app.palette.muted,
                        _ => unreachable!(),
                    };
                    let y = hit.text_area.y + offset as u16;
                    for x in 0..label.len() as u16 {
                        assert_eq!(buffer[(hit.text_area.x + x, y)].fg, color);
                    }
                    let pos = text_position_in_area(&buffer, hit.text_area, issue).unwrap();
                    assert_eq!(buffer[pos].fg, app.palette.text);
                }
                assert!(
                    !body.contains("Review found blocking issues")
                        && !body.contains("Review passed")
                        && !body.contains("Minimum"),
                    "{body}"
                );
            }
        }
    }
}

#[test]
fn review_clean_preview_shows_muted_selectable_no_findings_and_copies_it() {
    use crate::workflows::types::ReviewMinimum;
    let (_temp, root) = temp_root();
    let run = review_preview_task(&root, ReviewMinimum::Medium, json!([]));
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "review",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 120, 30);
        let hit = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .clone();
        assert_eq!(hit.dialog_area.width, 116);
        let (x, y) =
            text_position_in_area(&buffer, hit.text_area, "No findings.").expect("placeholder");
        assert_eq!((x, y), (hit.text_area.x, hit.text_area.y));
        assert_eq!(buffer[(x, y)].fg, app.palette.muted);
        assert!(!buffer[(x, y)].modifier.contains(Modifier::BOLD));
    }
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    let selection = app
        .dialog_body_selection
        .as_ref()
        .expect("placeholder is selectable");
    assert!(selection.has_selection());
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some("No findings."));
}

#[test]
fn review_preview_copy_findings_and_placeholder_with_history_without_io() {
    use crate::workflows::types::ReviewMinimum;
    for archived in [false, true] {
        for (blockers, expected_body) in [
            (
                json!([
                    {"impact": "low", "issue": "typo"},
                    {"impact": "high", "issue": "data loss\nsecond line"}
                ]),
                "[HIGH] data loss\nsecond line\n\n[LOW] typo",
            ),
            (json!([]), "No findings."),
        ] {
            let (_temp, root) = temp_root();
            let mut run = review_preview_task(&root, ReviewMinimum::Medium, blockers);
            let mut request = recorded_request();
            request.selection.step = "review".into();
            request.selection.role = Some(HarnessRole::WorkflowReview);
            run.metadata.step_executions[0].requests.push(request);
            let (mut app, tx, logs) = test_app_with_channels(root);
            let card = TaskCardSelection::Recent(run.metadata.id);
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
            click_step(&mut app, scope, card);
            let _guard = crate::tui::guarded_fs::forbid_io();
            let buffer = render_to_buffer(&mut app, 140, 48);
            let hit = app
                .layout
                .completion_result_body_hit
                .as_ref()
                .unwrap()
                .clone();
            let text = buffer_area_text(&buffer, hit.text_area);
            assert!(text.starts_with("Step"), "{text}");
            let displayed = text
                .lines()
                .map(str::trim_end)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(displayed.contains(expected_body), "{text}");
            assert!(
                !text.contains("Review found blocking issues")
                    && !text.contains("Review passed")
                    && !text.contains("Minimum"),
                "{text}"
            );
            app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
            app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
            let copied = take_test_clipboard_text().unwrap();
            let (table, body) = copied.split_once("\n\n").unwrap();
            assert!(table.starts_with("| Step |"), "{copied}");
            assert_eq!(body, expected_body, "{copied}");
            assert!(
                !copied.contains("Review found blocking issues")
                    && !copied.contains("Review passed")
                    && !copied.contains("Minimum"),
                "{copied}"
            );
        }
    }
}

#[test]
fn review_preview_ascii_and_narrow_compact_titles_without_io() {
    use crate::workflows::types::ReviewMinimum;
    for (blockers, expected_title) in [
        (
            json!([{"impact": "high", "issue": "blocking"}]),
            "[block] Review found blocking issues · Minimum High",
        ),
        (
            json!([{"impact": "medium", "issue": "optional"}]),
            "[pass] Review passed · Minimum High",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = review_preview_task(&root, ReviewMinimum::High, blockers);
        let (mut app, _tx, _logs) = test_app_with_channels(root);
        app.icon_mode = IconMode::Ascii;
        app.show_step_preview(CompletionResultDialog::for_step(
            &run,
            "review",
            Some(&run.metadata.step_executions[0]),
            None,
        ));
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 120, 30);
            let hit = app
                .layout
                .completion_result_body_hit
                .as_ref()
                .unwrap()
                .clone();
            let width = UnicodeWidthStr::width(expected_title);
            assert_eq!(
                buffer_row_text(
                    &buffer,
                    hit.dialog_area.y,
                    hit.dialog_area.x.saturating_add(1),
                    width as u16
                ),
                expected_title
            );
        }
    }
    let blocking_many = (1..=10)
        .map(|index| json!({"impact": "high", "issue": format!("Issue {index}")}))
        .collect::<Vec<_>>();
    let passing_many = (1..=10)
        .map(|index| json!({"impact": "low", "issue": format!("Issue {index}")}))
        .collect::<Vec<_>>();
    for (blocking, blockers, expected_title) in [
        (
            true,
            serde_json::Value::Array(blocking_many),
            "Blocked · Minimum High",
        ),
        (
            false,
            serde_json::Value::Array(passing_many),
            "Passed · Minimum High",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = review_preview_task(&root, ReviewMinimum::High, blockers);
        let (mut app, _tx, _logs) = test_app_with_channels(root);
        app.show_step_preview(CompletionResultDialog::for_step(
            &run,
            "review",
            Some(&run.metadata.step_executions[0]),
            None,
        ));
        let _guard = crate::tui::guarded_fs::forbid_io();
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 26, 12);
            let hit = app
                .layout
                .completion_result_body_hit
                .as_ref()
                .unwrap()
                .clone();
            assert!(hit.max_scroll > 0, "expected a scrollable review preview");
            let x = hit.dialog_area.x.saturating_add(1);
            let y = hit.dialog_area.y;
            let width = UnicodeWidthStr::width(expected_title) as u16;
            assert_eq!(
                buffer_row_text(&buffer, y, x, width),
                expected_title,
                "compact verdict was clipped"
            );
            let rest_width = hit
                .dialog_area
                .width
                .saturating_sub(2)
                .saturating_sub(width);
            let rest = buffer_row_text(&buffer, y, x.saturating_add(width), rest_width);
            assert!(
                rest.chars().all(|symbol| symbol == '─'),
                "unexpected title content: {rest:?}"
            );
            let border = buffer_row_text(&buffer, y, hit.dialog_area.x, hit.dialog_area.width);
            assert!(
                !border.chars().any(|symbol| symbol.is_ascii_digit()),
                "{border}"
            );
            let cell = &buffer[(x, y)];
            assert_eq!(
                cell.fg,
                if blocking {
                    app.palette.error
                } else {
                    app.palette.success
                }
            );
            assert!(cell.modifier.contains(Modifier::BOLD));
        }
    }
}

#[test]
fn review_invalid_or_unavailable_preview_keeps_neutral_title() {
    use crate::workflows::types::ReviewMinimum;
    let (_invalid_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "review", "output.json", "not json");
    run.metadata
        .runtime_options
        .get_or_insert_default()
        .review_minimum = ReviewMinimum::High;
    let (mut app, _tx, _logs) = test_app_with_channels(root.clone());
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "review",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 120, 30);
        let hit = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .clone();
        assert_eq!(
            buffer_row_text(
                &buffer,
                hit.dialog_area.y,
                hit.dialog_area.x.saturating_add(1),
                6
            ),
            "Review"
        );
        let body = buffer_area_text(&buffer, hit.text_area);
        assert!(body.contains("Result unavailable."), "{body}");
        assert!(
            !body.contains("Review passed") && !body.contains("Review found blocking issues"),
            "{body}"
        );
    }
    let (mut unavailable_app, _tx, _logs) = test_app_with_channels(root);
    unavailable_app.show_step_preview(CompletionResultDialog::for_step(&run, "review", None, None));
    let _guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut unavailable_app, 120, 30);
    let hit = unavailable_app
        .layout
        .completion_result_body_hit
        .as_ref()
        .unwrap()
        .clone();
    assert_eq!(
        buffer_row_text(
            &buffer,
            hit.dialog_area.y,
            hit.dialog_area.x.saturating_add(1),
            6
        ),
        "Review"
    );
    let body = buffer_area_text(&buffer, hit.text_area);
    assert!(body.contains("Result unavailable."), "{body}");
    assert!(
        !body.contains("Review passed") && !body.contains("Review found blocking issues"),
        "{body}"
    );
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

fn file_click(app: &mut TuiApp, x: u16, y: u16) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse_event(mouse(kind, x, y));
    }
}

#[test]
fn implement_row_approval_reuses_snapshot_and_rejects_stale_return() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt", "other"]);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    fs::write(worktree.join("tracked.txt"), "first\n").unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let origin = app.active_tab_id().unwrap();
    for i in 0..2 {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 36);
        let y = text
            .lines()
            .position(|s| s.contains("- tracked.txt"))
            .unwrap() as u16;
        let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 3;
        if i == 0 {
            app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
            app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), x + 4, y));
            app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x + 4, y));
            assert!(git_diff_tabs(&app).is_empty());
        }
        file_click(&mut app, x, y);
        drop(_guard);
        finish_diff_loads(&mut app);
        assert_eq!(git_diff_tabs(&app).len(), 1);
        let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
            panic!("{:?}", git_diff_tabs(&app)[0].content)
        };
        assert_side_text(doc, DiffSideForTest::Right, &["first"]);
        if i == 0 {
            app.activate_tab_by_id(origin);
            fs::write(worktree.join("tracked.txt"), "second\n").unwrap();
            let snapshot = git_diff_tabs(&app)[0].target.clone();
            app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
                .unwrap();
            finish_diff_loads(&mut app);
            assert_eq!(git_diff_tabs(&app).len(), 2);
            assert!(
                matches!(active_tab_kind(&app), Some(MainTabKind::GitDiff(d)) if d.target == snapshot)
            );
            let other = app
                .tabs
                .iter()
                .find(|t| matches!(&t.kind, MainTabKind::GitDiff(d) if d.target != snapshot))
                .unwrap()
                .id;
            app.close_tab_by_id(other);
            app.activate_tab_by_id(origin);
            assert!(app.pending_user_question_dialog().is_none());
            let key = app.dismissed_user_questions.iter().next().unwrap().clone();
            app.restore_dismissed_user_question(&key);
        }
    }
    app.close_active_tab();
    assert!(app.pending_user_question_dialog().is_some());
    let text = render_to_text(&mut app, 120, 36);
    let y = text
        .lines()
        .position(|s| s.contains("- tracked.txt"))
        .unwrap() as u16;
    let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 2;
    file_click(&mut app, x, y);
    app.recent_tasks[0]
        .metadata
        .step_mut("implement")
        .unwrap()
        .pending_question = None;
    app.close_active_tab();
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn implement_row_preview_wrapping_and_return() {
    for archived in [false, true] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        let name = format!("src/{}終.rs", "unicode_".repeat(26));
        let (mut run,_)=single_artifact_recent_task(&root,"implement","output.json",&json!({
            "summary":"summary\n".repeat(50),"validation_summary":"checked","changed_files":[name],
            "file_line_stats":[{"path":name,"added":42,"deleted":1,"modified":0}]
        }).to_string());
        run.metadata.step_executions[0]
            .requests
            .push(recorded_request());
        let card = TaskCardSelection::Recent(run.metadata.id);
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
        click_step(&mut app, scope, card);
        let _guard = crate::tui::guarded_fs::forbid_io();
        for width in [120, 96] {
            render_to_text(&mut app, width, 30);
            app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
            let text = render_to_text(&mut app, width, 30);
            let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
            let y = text
                .lines()
                .enumerate()
                .find(|(i, s)| *i >= hit.text_area.y as usize && s.contains("42"))
                .unwrap_or_else(|| panic!("{text}"))
                .0 as u16;
            let x = hit.text_area.right() - 2;
            let scroll = hit.scroll;
            let reading = app.dialog_reading.clone();
            assert!(scroll > 0);
            file_click(&mut app, x, y);
            assert_eq!(git_diff_tabs(&app).len(), 1);
            assert!(
                matches!(&git_diff_tabs(&app)[0].target,GitDiffTarget::Saved(t) if t.path==name)
            );
            let diff = app.active_tab_id().unwrap();
            app.open_core_tab(MainView::Charts);
            app.dialog_reading = None;
            render_to_text(&mut app, 80, 30);
            app.activate_tab_by_id(diff);
            app.close_active_tab();
            assert_eq!(app.dialog_reading, reading);
            assert!(reading.is_some());
            assert_eq!(
                app.pending_completion_result_dialog().unwrap().body_scroll,
                scroll
            );
            let resized = render_to_text(&mut app, 80, 30);
            assert!(resized.contains("unicode_"), "{resized}");
        }
    }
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

#[test]
fn numbered_rework_checkpoint_diff_pins_saved_patch_without_render_io() {
    let (_temp, root) = temp_git_root();
    let step = "rework-2";
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        step,
        "Approve?",
        UserQuestionPresentation::Checkpoint { step: step.into() },
        OffsetDateTime::now_utc(),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    write_json(
        step_artifact_path(&run, step),
        &json!({
            "summary": "Repaired",
            "validation_summary": "checked",
            "changed_files": ["tracked.txt"],
            "file_line_stats": null,
            "patch_artifact": null
        }),
    )
    .unwrap();
    let worktree = crate::git::GitRepo::require(&root)
        .unwrap()
        .create_worktree(run.metadata.id, step)
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let repair = metadata.step_mut(step).unwrap();
    repair.worktree = Some(worktree.clone());
    repair.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
        trigger: crate::artifacts::ReworkTrigger::Review,
        execution: 1,
    });
    store.replace_metadata(&metadata).unwrap();
    fs::write(worktree.join("tracked.txt"), "saved-repair\n").unwrap();
    let patch = crate::git::GitRepo::diff_binary(&worktree).unwrap();
    store.write_patch_artifacts(step, &patch).unwrap();
    fs::write(worktree.join("tracked.txt"), "later-edit\n").unwrap();
    let mut app = test_app(root);
    assert_eq!(
        app.open_implementation_checkpoint_diff_tabs(run.metadata.id, step)
            .unwrap(),
        1
    );
    finish_diff_loads(&mut app);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 130, 36);
        assert!(text.contains("Rework #2 · cumulative snapshot"), "{text}");
        assert!(text.contains("saved-repair"), "{text}");
        assert!(!text.contains("later-edit"));
    }
}

#[test]
fn implement_row_saved_patch_pins_execution_and_handles_missing_blob() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    let target = GitDiffTarget::Saved(Box::new(SavedDiff {
        task: run.metadata.id,
        step: "implement".into(),
        sequence: execution.sequence,
        path: "tracked.txt".into(),
        live: None,
    }));
    let load = || load_git_diff_target_content(&root, &target);
    assert!(matches!(load(), GitDiffContent::Unreadable(_)));
    fs::write(root.join("tracked.txt"), "saved\n").unwrap();
    let original = crate::git::GitRepo::diff_binary(&root).unwrap();
    fs::write(&patch, &original).unwrap();
    fs::write(root.join("tracked.txt"), "later\n").unwrap();
    run.metadata.step_mut("implement").unwrap().attempts += 1;
    run.metadata
        .record_step_execution_start("implement", 2, OffsetDateTime::now_utc());
    store.replace_metadata(&run.metadata).unwrap();
    let content = load();
    let GitDiffContent::Diff(doc) = content else {
        panic!("{content:?}")
    };
    assert_side_text(&doc, DiffSideForTest::Left, &["base"]);
    assert_side_text(&doc, DiffSideForTest::Right, &["saved"]);
    assert!(doc.right_title.contains("Saved snapshot"));
    fs::write(&patch, original.replace("+saved", "+wrong")).unwrap();
    assert!(matches!(load(), GitDiffContent::Unreadable(_)));
    fs::write(&patch,"diff --git a/tracked.txt b/tracked.txt\nindex 12345678..87654321 100644\n--- a/tracked.txt\n+++ b/tracked.txt\n@@ -7 +7 @@\n-a\n+b\n@@ -15 +15 @@\n-c\n+d\n").unwrap();
    let GitDiffContent::Diff(doc) = load() else {
        panic!("missing sections")
    };
    assert!(doc.right_title.contains("Saved sections only"));
    assert_eq!(doc.rows.last().unwrap().right.as_ref().unwrap().number, 15);
    let mut app = test_app(root.clone());
    let mut tab = GitDiffTab::new(target.clone(), GitDiffContent::Diff(doc.clone()));
    tab.layout_mode = GitDiffLayoutMode::Unified;
    app.push_tab(MainTabKind::GitDiff(tab));
    let text = render_to_text(&mut app, 110, 36);
    let gap = text
        .lines()
        .find(|s| s.contains("omitted lines"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(!gap.contains('0'), "{gap}");
    assert!(
        doc.rows
            .iter()
            .any(|r| r.left.as_ref().is_some_and(|l| l.text.contains("omitted")))
    );
}

#[test]
fn implement_row_grouped_child_and_background_close() {
    let (_temp, root) = temp_root();
    let done = TaskStatus::Completed;
    let (parent, first, mut second) = dashboard_subtask_group_tasks(&root, done, done, done);
    let card = TaskCardSelection::Recent(parent.metadata.id);
    let child = second.metadata.id;
    second.metadata.steps[0].id = "implement".into();
    record_test_step_executions(&mut second.metadata);
    let dir = second
        .task_dir
        .join(&second.metadata.step_executions[0].execution_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("output.json"),
        json!({"summary":"child","validation_summary":"ok","changed_files":["child.rs"]})
            .to_string(),
    )
    .unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![parent, first, second];
    app.open_core_tab(MainView::Dashboard);
    for background in [false, true] {
        click_step(&mut app, TaskDetailHitScope::Dashboard, card);
        let text = render_to_text(&mut app, 140, 36);
        let y = text
            .lines()
            .position(|s| s.contains("- child.rs"))
            .unwrap_or_else(|| panic!("{text}")) as u16;
        let x = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .text_area
            .x
            + 2;
        file_click(&mut app, x, y);
        assert!(matches!(&git_diff_tabs(&app)[0].target,GitDiffTarget::Saved(t) if t.task==child));
        let id = app.active_tab_id().unwrap();
        if background {
            app.open_core_tab(MainView::Charts);
        }
        app.close_tab_by_id(id);
        if background {
            assert!(matches!(
                active_tab_kind(&app),
                Some(MainTabKind::Core(MainView::Charts))
            ));
            assert!(app.pending_completion_result_dialog().is_none());
        } else {
            assert_eq!(app.selected_task_card, Some(card));
            assert_eq!(
                app.pending_completion_result_dialog().unwrap().task_id,
                child
            );
            app.handle_completion_result_dialog_key(KeyEvent::new(
                KeyCode::Esc,
                KeyModifiers::NONE,
            ));
        }
    }
}

#[test]
fn implement_row_released_worktree_uses_saved_rename_for_both_names() {
    let (_temp, root) = temp_git_root();
    let run = implementation_checkpoint_task(&root, &["tracked.txt", "renamed.txt"]);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    crate::git::run_git_at(&root, ["mv", "tracked.txt", "renamed.txt"]).unwrap();
    fs::write(&patch, crate::git::GitRepo::diff_binary(&root).unwrap()).unwrap();
    let mut app = test_app(root);
    let origin = app.active_tab_id().unwrap();
    let mut first = None;
    for name in ["tracked.txt", "renamed.txt", "tracked.txt", "renamed.txt"] {
        let text = render_to_text(&mut app, 120, 36);
        let y = text
            .lines()
            .position(|s| s.contains(&format!("- {name}")))
            .unwrap() as u16;
        let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 3;
        file_click(&mut app, x, y);
        if name == "renamed.txt" {
            finish_diff_loads(&mut app);
            let text = render_to_text(&mut app, 120, 36);
            assert!(text.contains("Saved snapshot"), "{text}");
        }
        assert_eq!(git_diff_tabs(&app).len(), 1);
        let id = app.active_tab_id().unwrap();
        assert_eq!(*first.get_or_insert(id), id);
        app.activate_tab_by_id(origin);
        let key = app.dismissed_user_questions.iter().next().unwrap().clone();
        app.restore_dismissed_user_question(&key);
    }
}

#[test]
fn implement_row_saved_add_delete_binary_and_size_limit() {
    let (_temp, root) = temp_git_root();
    let run =
        implementation_checkpoint_task(&root, &["tracked.txt", "added.txt", "binary.dat", "big"]);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    fs::write(root.join("added.txt"), "no final newline").unwrap();
    fs::write(root.join("binary.dat"), [0, 1, 2]).unwrap();
    fs::write(root.join("big"), "x".repeat(FILE_SIZE_LIMIT as usize + 1)).unwrap();
    crate::git::run_git_at(&root, ["add", "added.txt", "binary.dat", "big"]).unwrap();
    crate::git::run_git_at(&root, ["rm", "tracked.txt"]).unwrap();
    fs::write(&patch, crate::git::GitRepo::diff_binary(&root).unwrap()).unwrap();
    let load = |name: &str| {
        load_git_diff_target_content(
            &root,
            &GitDiffTarget::Saved(Box::new(SavedDiff {
                task: run.metadata.id,
                step: "implement".into(),
                sequence: execution.sequence,
                path: name.into(),
                live: None,
            })),
        )
    };
    let added = load("added.txt");
    let GitDiffContent::Diff(doc) = added else {
        panic!("{added:?}")
    };
    assert_side_text(&doc, DiffSideForTest::Right, &["no final newline"]);
    let GitDiffContent::Diff(doc) = load("tracked.txt") else {
        panic!("missing deletion")
    };
    assert_side_text(&doc, DiffSideForTest::Left, &["base"]);
    assert!(matches!(load("binary.dat"), GitDiffContent::Binary));
    assert!(matches!(load("big"), GitDiffContent::TooLarge(_)));
    assert!(matches!(load("../unsafe"), GitDiffContent::Unreadable(_)));
}

#[test]
fn implement_row_stopped_checkpoint_opens_saved_binary_and_rejects_truncation() {
    use crate::workflows::types::{ImplementationResult, PermissionPosture, Step};
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["binary.dat"]);
    let id = run.metadata.id;
    let store = ArtifactStore::find_from(&root, id).unwrap();
    let step = Step::harness::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        Vec::new(),
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap();
    run.metadata
        .set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    run.metadata.status = TaskStatus::Blocked;
    let step = run.metadata.step_mut("implement").unwrap();
    step.status = StepStatus::Blocked;
    step.pending_question = None;
    step.error = Some("checkpoint blocked the workflow".into());
    store.replace_metadata(&run.metadata).unwrap();
    store.remove_question("implement").unwrap();
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let path = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    fs::write(root.join("binary.dat"), [0, 1, 2]).unwrap();
    let patch = crate::git::GitRepo::diff_binary(&root).unwrap();
    fs::write(&path, &patch).unwrap();
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    app.resume_selected_dashboard_task(&tx);
    let text = render_to_text(&mut app, 120, 36);
    let y = text
        .lines()
        .position(|s| s.contains("- binary.dat"))
        .unwrap_or_else(|| panic!("{text}")) as u16;
    let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 2;
    file_click(&mut app, x, y);
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 120, 36);
    assert!(
        text.contains("Saved snapshot") && text.contains("Binary file"),
        "{text}"
    );
    let target = git_diff_tabs(&app)[0].target.clone();
    app.close_active_tab();
    assert!(
        app.pending_user_question_dialog()
            .unwrap()
            .question_path
            .is_none()
    );
    for end in ["GIT binary patch\n", "\n\n"] {
        let (prefix, _) = patch.split_once(end).unwrap();
        fs::write(&path, format!("{prefix}{end}")).unwrap();
        assert!(matches!(
            load_git_diff_target_content(&root, &target),
            GitDiffContent::Unreadable(_)
        ));
    }
}

#[test]
fn implement_row_preview_returns_to_finished_task_card() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        &json!({
            "summary":"done", "validation_summary":"checked", "changed_files":["file.rs"]
        })
        .to_string(),
    );
    let id = run.metadata.id;
    let mut app = test_app(root);
    let key = seed_active_task_for_finished_task(&mut app, id, run.task_dir.clone());
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    click_step(
        &mut app,
        TaskDetailHitScope::Dashboard,
        TaskCardSelection::Active(key),
    );
    let text = render_to_text(&mut app, 120, 36);
    let y = text
        .lines()
        .position(|s| s.contains("- file.rs"))
        .unwrap_or_else(|| panic!("{text}")) as u16;
    let x = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .unwrap()
        .text_area
        .x
        + 3;
    file_click(&mut app, x, y);
    assert_eq!(git_diff_tabs(&app).len(), 1);
    app.active_tasks.remove(&key);
    app.dashboard_frame_cache.clear();
    app.close_active_tab();
    let preview = app.pending_completion_result_dialog().unwrap();
    assert_eq!(
        preview.origin.unwrap().selection,
        TaskCardSelection::Recent(id)
    );
    assert!(render_to_text(&mut app, 120, 36).contains("- file.rs"));
    assert_eq!(app.selected_task_card, Some(TaskCardSelection::Recent(id)));
}

#[test]
fn implement_row_live_modes_and_binary_rename_aliases() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("old.bin"), [0, 1, 2]).unwrap();
    commit_all(&root, "add binary");
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt", "old.bin", "new.bin"]);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    crate::git::run_git_at(&worktree, ["config", "core.filemode", "false"]).unwrap();
    crate::git::run_git_at(&worktree, ["update-index", "--chmod=+x", "tracked.txt"]).unwrap();
    crate::git::run_git_at(&worktree, ["mv", "old.bin", "new.bin"]).unwrap();
    let mut app = test_app(root);
    app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
        .unwrap();
    finish_diff_loads(&mut app);
    let tabs = git_diff_tabs(&app);
    assert_eq!(tabs.len(), 2);
    let GitDiffContent::Diff(doc) = &tabs[0].content else {
        panic!("{tabs:?}")
    };
    assert!(!doc.clean);
    assert!(doc.newline_note.contains("100644 → 100755"));
    assert!(matches!(tabs[1].content, GitDiffContent::Binary));
    app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
        .unwrap();
    assert_eq!(git_diff_tabs(&app).len(), 2);
}

#[test]
fn implement_row_git_prefixes_and_mixed_quoted_renames() {
    let (_temp, root) = temp_git_root();
    let old = "old name.txt";
    let new = "日本語.txt";
    fs::write(root.join(old), "original\n").unwrap();
    commit_all(&root, "add old name");
    let run = implementation_checkpoint_task(&root, &[old, new, "tracked.txt"]);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    crate::git::run_git_at(&root, ["mv", old, new]).unwrap();
    fs::write(root.join("tracked.txt"), "edited\n").unwrap();
    for config in [
        "diff.noprefix=false",
        "diff.mnemonicPrefix=true",
        "diff.noprefix=true",
    ] {
        let text = crate::git::run_git_at(
            &root,
            [
                "-c",
                config,
                "-c",
                "core.quotePath=true",
                "diff",
                "--binary",
                "HEAD",
                "--",
            ],
        )
        .unwrap();
        fs::write(&patch, &text).unwrap();
        for path in [old, new, "tracked.txt"] {
            let target = GitDiffTarget::Saved(Box::new(SavedDiff {
                task: run.metadata.id,
                step: "implement".into(),
                sequence: execution.sequence,
                path: path.into(),
                live: None,
            }));
            let content = load_git_diff_target_content(&root, &target);
            let GitDiffContent::Diff(doc) = content else {
                panic!("{config} {content:?} {text}")
            };
            if path == "tracked.txt" {
                assert_side_text(&doc, DiffSideForTest::Right, &["edited"]);
            } else {
                assert_eq!(doc.left_title, old);
                assert_eq!(doc.right_title, new);
            }
        }
    }
}

#[test]
fn implement_row_reuses_expired_bulk_tab_with_saved_fallback() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let (store, _) = attach_implementation_worktree(&root, &mut run);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let path = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    fs::write(root.join("tracked.txt"), "saved\n").unwrap();
    fs::write(path, crate::git::GitRepo::diff_binary(&root).unwrap()).unwrap();
    let mut app = test_app(root);
    let origin = app.active_tab_id().unwrap();
    app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
        .unwrap();
    let bulk = app.active_tab_id().unwrap();
    run.metadata.step_mut("implement").unwrap().worktree = None;
    store.replace_metadata(&run.metadata).unwrap();
    finish_diff_loads(&mut app);
    assert!(matches!(
        git_diff_tabs(&app)[0].content,
        GitDiffContent::Unreadable(_)
    ));
    app.activate_tab_by_id(origin);
    let text = render_to_text(&mut app, 120, 36);
    let y = text
        .lines()
        .position(|s| s.contains("- tracked.txt"))
        .unwrap_or_else(|| panic!("{text}")) as u16;
    let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 2;
    file_click(&mut app, x, y);
    finish_diff_loads(&mut app);
    assert_eq!(app.active_tab_id(), Some(bulk));
    assert_eq!(git_diff_tabs(&app).len(), 1);
    let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
        panic!("missing fallback")
    };
    assert!(doc.right_title.contains("Saved snapshot"));
    assert_side_text(doc, DiffSideForTest::Right, &["saved"]);
}

#[test]
fn implementation_preview_markdown_history_copy_preserves_fields_without_io() {
    let (_temp, root) = temp_root();
    let summary = "## Result\n\nRendered **bold** item with `code`.\n\n- parent\n  - child\n\n```rust\nfn main() {}\n```";
    let validation = "| Check | Result |\n|---|---|\n| tests | pass |\n\n[jump](#result)";
    let (mut run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        &json!({
            "summary": summary,
            "validation_summary": validation,
            "changed_files": ["src/lib.rs"]
        })
        .to_string(),
    );
    let mut request = recorded_request();
    request.selection.step = "implement".into();
    request.selection.role = Some(HarnessRole::WorkflowImplement);
    run.metadata.step_executions[0].requests.push(request);
    let card = TaskCardSelection::Recent(run.metadata.id);
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    click_step(&mut app, TaskDetailHitScope::Dashboard, card);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 140, 48);
        let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
        let text = buffer_area_text(&buffer, hit.text_area);
        assert!(text.contains("Step"), "{text}");
        assert!(text.contains("Result"), "{text}");
        assert!(text.contains("bold"), "{text}");
        assert!(text.contains("tests"), "{text}");
    }
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let copied = take_test_clipboard_text().unwrap();
    let (table, body) = copied.split_once("\n\n").unwrap();
    assert!(table.starts_with("| Step |"), "{table}");
    assert!(body.contains(summary), "{body}");
    assert!(body.contains(validation), "{body}");
    assert!(body.contains("Changed files (1) · cumulative"), "{body}");
    assert!(body.contains("- src/lib.rs"), "{body}");
}

#[test]
fn implementation_preview_markdown_narrow_resize_links_and_partial_copy_without_io() {
    let (_temp, root) = temp_root();
    fs::write(root.join("guide.md"), "# Guide\n\nDetails").unwrap();
    let summary = format!(
        "[jump](#checks) [guide](guide.md)\n\nRendered **bold** verification.\n\n{}\n\n## Checks",
        "filler\n\n".repeat(20)
    );
    let (run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        &json!({
            "summary": summary,
            "validation_summary": "| Check | Result |\n|---|---|\n| tests | pass |",
            "changed_files": ["src/lib.rs"]
        })
        .to_string(),
    );
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "implement",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for width in [120u16, 50, 120] {
        render_to_text(&mut app, width, 40);
    }
    let buffer = render_to_buffer(&mut app, 120, 40);
    let (x, y) = text_position(&buffer, "jump").expect("anchor link");
    assert!(app.activate_document_link(x, y));
    assert!(app.pending_completion_result_dialog().unwrap().body_scroll > 0);
    app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    let buffer = render_to_buffer(&mut app, 120, 40);
    let body_area = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .unwrap()
        .text_area;
    let (x, y) = text_position_in_area(&buffer, body_area, "Rendered").expect("summary text");
    let end_x = x + "Rendered bold".len() as u16;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), end_x, y));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), end_x, y));
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let selected = take_test_clipboard_text().unwrap();
    assert!(selected.contains("Rendered bold"), "{selected}");
    assert!(!selected.contains("Validation summary"), "{selected}");
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.contains(&summary), "{copied}");
    assert!(
        copied.contains("| Check | Result |\n|---|---|\n| tests | pass |"),
        "{copied}"
    );
    drop(_guard);
    app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    let buffer = render_to_buffer(&mut app, 120, 40);
    let body_area = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .unwrap()
        .text_area;
    let (x, y) = text_position_in_area(&buffer, body_area, "guide.md").expect("file link hint");
    assert!(
        app.activate_document_link(x, y),
        "{}",
        buffer_to_text(&buffer)
    );
    let Some(MainTabKind::File(tab)) = active_tab_kind(&app) else {
        panic!("{:?}", app.error_message)
    };
    assert_same_path(&tab.path, &root.join("guide.md"));
}

#[test]
fn implementation_preview_rejects_blank_summaries_and_renders_compact_narrow_markdown() {
    for (summary, validation) in [("", "ok"), ("ok", "  \n")] {
        let (_temp, root) = temp_root();
        let (run, _) = single_artifact_recent_task(
            &root,
            "implement",
            "output.json",
            &json!({
                "summary": summary,
                "validation_summary": validation,
                "changed_files": []
            })
            .to_string(),
        );
        let (mut app, _, _) = test_app_with_channels(root);
        app.show_step_preview(CompletionResultDialog::for_step(
            &run,
            "implement",
            Some(&run.metadata.step_executions[0]),
            None,
        ));
        let buffer = render_to_buffer(&mut app, 100, 30);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Result unavailable."), "{text}");
        let body = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .expect("unavailable result body");
        let body_text = buffer_area_text(&buffer, body.text_area);
        let compact = body_text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            compact.contains("Implementation and validation summaries must be non-empty."),
            "{body_text}"
        );
    }

    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "implement",
        "output.json",
        &json!({
            "summary": "## Result\n\nRendered **bold** text.",
            "validation_summary": "| A | B |\n|---|---|\n| one | two |",
            "changed_files": ["src/lib.rs"]
        })
        .to_string(),
    );
    let (mut app, _, _) = test_app_with_channels(root);
    app.show_step_preview(CompletionResultDialog::for_step(
        &run,
        "implement",
        Some(&run.metadata.step_executions[0]),
        None,
    ));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for width in [120u16, 40, 120] {
        let buffer = render_to_buffer(&mut app, width, 40);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Result"), "{text}");
        assert!(text.contains("Rendered"), "{text}");
        assert!(text.contains("one"), "{text}");
        assert!(text.contains("Changed files (1)"), "{text}");
        assert!(text.contains("- src/lib.rs"), "{text}");
    }
}
