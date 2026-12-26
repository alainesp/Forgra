use super::*;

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
        for (columns, rows, expected) in [
            (161, 90, 144),
            (161, 90, 144),
            (220, 36, width),
            (161, 90, 144),
        ] {
            let text = render_to_text(&mut app, columns, rows);
            let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
            let popup = hit.dialog_area;
            assert_eq!((popup.width, popup.height), (expected, height));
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
                        images: None,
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
                            subtask_indicator: None,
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
    let (_temp, root) = temp_git_root();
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
