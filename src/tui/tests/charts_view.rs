use super::*;

#[tokio::test]
async fn charts_worker_only_refreshes_visible_generations() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.service_charts(&tx);
    assert!(!app.chart_loading);
    app.open_core_tab(MainView::Charts);
    app.service_charts(&tx);
    assert!(app.chart_loading);
    app.refresh_tasks();
    app.handle_tui_message(rx.recv().await.unwrap());
    assert!(app.chart_generation.is_some());
    assert!(app.charts.cached_aggregation().is_some());
    app.service_charts(&tx);
    app.handle_tui_message(rx.recv().await.unwrap());
    assert!(app.charts.cached_aggregation().is_some());
    app.refresh_tasks();
    app.service_charts(&tx);
    assert!(app.chart_loading);
    app.open_core_tab(MainView::Dashboard);
    app.service_charts(&tx);
    app.open_core_tab(MainView::Charts);
    app.handle_tui_message(rx.recv().await.unwrap());
    assert_eq!(app.chart_generation, None);
    assert!(!app.chart_loading);
    assert!(app.charts.cached_aggregation().is_some());
}

#[test]
fn acp_historical_retries_match_in_charts_forecasts_and_task_output() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let usage = StepUsageMetrics {
        tokens_read: 40_000,
        ..Default::default()
    };
    let audits = ["GPT-OSS 120B", "Gemini 4 Neon (High)"].map(|model| {
        let mut audit = dashboard_harness_invocation_audit(
            "ask",
            1,
            HarnessInvocationStatus::Completed,
            model,
            usage,
        );
        audit.harness = HarnessKind::Antigravity;
        audit.actual = None;
        audit
    });
    let [mut first, mut retry] = audits;
    first.status = HarnessInvocationStatus::Failed;
    retry.invocation_index = 2;
    let mut step = dashboard_priced_step("ask", Some(HarnessKind::Antigravity), "", usage);
    step.usage.saturating_add_assign(usage);
    step.latest_harness_invocation = Some((&retry).into());
    let mut metadata = TaskMetadata::new("ask workflow", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![step];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("ask", "historical prompt").unwrap();
    store
        .write_harness_invocations("ask", &[first, retry])
        .unwrap();

    let mut app = test_app(root);
    app.refresh_tasks();
    app.refresh_chart_cache();
    let totals = &app.charts.cached_aggregation().unwrap().totals;
    assert_eq!(totals.known_cost_usd, 0.12);
    let header = &app.dashboard_task_projections[&metadata.id].transcripts["01-ask/transcript.md"];
    assert_eq!(header.tokens.tokens_read, 80_000);
    assert_eq!(header.cost.text().as_deref(), Some("~$0.12+"));
    let projected = &app.dashboard_task_projections[&metadata.id].cost;
    assert_eq!(projected.known_usd, 0.12);
    assert_eq!(projected.unpriced_usage.tokens_read, 40_000);
    let history = forecast_history_samples(app.recent_task(metadata.id).unwrap());
    metadata.steps[0].status = StepStatus::Pending;
    let bands = estimate_candidate_task_cost_bands(&history, &metadata, now);
    assert_eq!(bands[0].band.mean_usd, 0.12);
    let frame = render_first_step_folder(&mut app, metadata.id);
    assert!(frame.contains("~$0.12+"), "{frame}");
    assert!(!frame.contains("Google API rates"), "{frame}");
    assert!(!frame.contains("Assumed the requested model"), "{frame}");
}

#[test]
fn codex_rate_limit_parser_uses_current_fields_for_display_and_forecast() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": { "windowDurationMins": 300, "usedPercent": 12 },
                    "secondary": { "windowDurationMins": 10080, "usedPercent": 44 },
                    "rateLimitReachedType": "primary"
                }
            },
            "rateLimitResetCredits": {
                "availableCount": 2
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.windows.len(), 2);
    assert_eq!(limits.codex_five_hour_window().unwrap().used_percent, 12.0);
    assert_eq!(limits.codex_weekly_window().unwrap().used_percent, 44.0);
    assert!(limits.explicit_reached);
    assert_eq!(limits.reset_credits.available_count(), Some(2));

    let entry = HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::CodexUsage(limits, 1_700_000_000),
    };
    let detail_text =
        harness_limits_detail_lines_at(std::slice::from_ref(&entry), false, None, None, 0)
            .join("\n");
    assert!(detail_text.contains("  5h       0% left"));
    assert!(detail_text.contains("  weekly   0% left"));
    assert!(detail_text.contains("Reset Credits  [ Use banked reset ]"));
    assert_eq!(
        harness_limits_footer(&[entry], false).unwrap(),
        ("Codex 5h 0% wk 0%".to_owned(), FooterTone::Error)
    );
}

#[test]
fn codex_rate_limit_forecast_skips_missing_windows() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(10);
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "partial-limit",
                now - time::Duration::hours(1),
                1,
            )
        })
        .collect::<Vec<_>>();
    let limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status_with_windows(
            vec![ProviderRateLimitWindow {
                duration_mins: CODEX_WEEKLY_WINDOW_MINS,
                used_percent: 25.0,
                resets_at_epoch_secs: Some((now + time::Duration::hours(1)).unix_timestamp()),
            }],
            false,
        ),
    }];

    let (_, estimates) = measured_limits(&limit_task_metadata(&history, []), &[], &limits, now);

    assert_eq!(estimates.len(), 1);
    assert_eq!(estimates[0].windows.len(), 1);
    assert_eq!(estimates[0].windows[0].kind, LimitWindowKind::Weekly);
}

#[test]
fn opencode_go_charts_labels_select_and_filter_by_original_id() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "wf", TaskStatus::Completed);
    run.metadata.steps = vec![
        dashboard_priced_step(
            "plan",
            Some(HarnessKind::OpenCode),
            "opencode-go/gpt-6-luna",
            StepUsageMetrics {
                tokens_read: 3,
                ..Default::default()
            },
        ),
        dashboard_priced_step(
            "implement",
            Some(HarnessKind::OpenCode),
            "opencode-go/glm-5.4",
            StepUsageMetrics {
                tokens_read: 5,
                ..Default::default()
            },
        ),
    ];
    app.recent_tasks = vec![run];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.activate_charts_filter(ChartsFilterKind::Model);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 110, 40);
            assert!(text.contains("[ ] gpt-6-luna"), "{text}");
            assert!(text.contains("[ ] glm-5.4"), "{text}");
            assert!(!text.contains("opencode-go/"), "{text}");
        }
    }
    let gpt = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ChartsPickerEntry(1))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        gpt.area.x,
        gpt.area.y,
    ));
    app.chart_picker_action(ChartPickerAction::Apply);
    assert!(render_to_text(&mut app, 110, 40).contains("Model gpt-6-luna"));
    assert!(
        load_tui_state(&root)
            .0
            .charts
            .models
            .contains("opencode-go/gpt-6-luna")
    );
}

#[test]
fn opencode_go_charts_collisions_show_full_identifiers() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "wf", TaskStatus::Completed);
    run.metadata.steps = vec![
        dashboard_priced_step(
            "plan",
            Some(HarnessKind::OpenCode),
            "opencode-go/glm-5.4",
            StepUsageMetrics::default(),
        ),
        dashboard_priced_step(
            "implement",
            Some(HarnessKind::OpenCode),
            "glm-5.4",
            StepUsageMetrics::default(),
        ),
    ];
    app.recent_tasks = vec![run];
    app.charts.filters.models.insert("glm-5.4".into());
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.activate_charts_filter(ChartsFilterKind::Model);
    let _guard = super::super::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 110, 40);
    assert!(text.contains("[ ] opencode-go/glm-5.4"), "{text}");
    assert!(text.contains("[x] glm-5.4"), "{text}");
}

#[test]
fn charts_cold_and_warm_navigation_filter_editing_and_resizing_are_disk_free() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Charts);
    let mut task = dashboard_recent_task(
        &root,
        "workflow-with-a-very-long-name",
        TaskStatus::Completed,
    );
    task.metadata.steps = (0..30)
        .map(|i| {
            dashboard_priced_step(
                &format!("long-step-name-{i}"),
                Some(HarnessKind::Codex),
                "gpt-5.3-codex",
                StepUsageMetrics {
                    tokens_read: 20000,
                    ..Default::default()
                },
            )
        })
        .collect();
    app.recent_tasks = vec![task];
    for warm in [false, true] {
        if warm {
            app.refresh_chart_cache();
        }
        let _guard = super::super::guarded_fs::forbid_io();
        for icons in [IconMode::Ascii, IconMode::Unicode] {
            app.icon_mode = icons;
            for (width, height) in [(140, 42), (80, 24), (34, 12), (20, 6)] {
                for view in [
                    ChartView::Trends,
                    ChartView::Breakdown,
                    ChartView::Tasks,
                    ChartView::Code,
                ] {
                    app.switch_chart_view(view);
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    for key in [
                        KeyCode::Home,
                        KeyCode::PageDown,
                        KeyCode::End,
                        KeyCode::Right,
                    ] {
                        app.handle_charts_key(KeyEvent::new(key, KeyModifiers::NONE));
                        terminal
                            .draw(|frame| app.render_charts(frame, frame.area(), 0, 0, true))
                            .unwrap();
                    }
                    let text = buffer_to_text(terminal.backend().buffer());
                    if !warm {
                        assert!(text.contains("Loading charts"), "{text}")
                    }
                    if icons == IconMode::Ascii {
                        assert!(text.is_ascii(), "{text}")
                    }
                    if warm && width >= 80 && view == ChartView::Breakdown {
                        assert!(text.contains("Codex 5h"), "{text}")
                    }
                }
            }
            for code in [
                KeyCode::Char('f'),
                KeyCode::Tab,
                KeyCode::Char(' '),
                KeyCode::Char('r'),
                KeyCode::Esc,
            ] {
                app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
                    .unwrap();
                render_to_buffer(&mut app, 80, 24);
            }
        }
    }
}

#[test]
fn charts_compact_views_keep_full_range_totals_reachable() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut first = dashboard_recent_task(&root, "first", TaskStatus::Completed);
    let mut second = dashboard_recent_task(&root, "second", TaskStatus::Completed);
    first.metadata.steps = vec![dashboard_priced_step(
        "plan",
        Some(HarnessKind::Codex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            tokens_written: 250_000,
            tokens_cached: 500_000,
            ..Default::default()
        },
    )];
    first.metadata.steps[0].completed_at = Some(OffsetDateTime::now_utc() - time::Duration::DAY);
    first.metadata.steps[0].accumulated_elapsed_ms = 1000;
    second.metadata.steps = vec![dashboard_priced_step("tests", None, "", Default::default())];
    second.metadata.steps[0].accumulated_elapsed_ms = 2000;
    app.recent_tasks = vec![first, second];
    app.refresh_chart_cache();
    let _guard = super::super::guarded_fs::forbid_io();
    for (width, height) in [(20, 6), (34, 8), (20, 14)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        for (view, key) in [
            (ChartView::Trends, KeyCode::Down),
            (ChartView::Breakdown, KeyCode::Right),
            (ChartView::Tasks, KeyCode::Right),
            (ChartView::Code, KeyCode::Down),
        ] {
            app.switch_chart_view(view);
            let mut text = String::new();
            for _ in 0..24 {
                terminal
                    .draw(|frame| app.render_charts(frame, frame.area(), 0, 0, true))
                    .unwrap();
                text.push_str(&buffer_to_text(terminal.backend().buffer()));
                if text.contains("Step time 3s") {
                    break;
                }
                app.handle_charts_key(KeyEvent::new(key, KeyModifiers::NONE));
            }
            for label in ["Cost ~$4.46", "Tokens 1.2M", "Tasks 2", "Step time 3s"] {
                assert!(text.contains(label), "{view:?} {width}x{height} {label}");
            }
            if view == ChartView::Trends {
                assert!(!text.contains('?'), "{text}");
            }
        }
    }
}

#[test]
fn charts_empty_history_filtered_results_and_clickable_recovery() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Charts);
    app.refresh_chart_cache();
    assert!(render_to_text(&mut app, 120, 36).contains("No workflow history"));
    let mut run = dashboard_recent_task(&root, "model-activity", TaskStatus::Completed);
    run.metadata.steps = vec![dashboard_priced_step(
        "plan",
        Some(HarnessKind::Codex),
        "unpriced-model",
        StepUsageMetrics {
            tokens_read: 666,
            ..Default::default()
        },
    )];
    app.recent_tasks = vec![run];
    app.charts.filters.models.insert("missing-model".into());
    app.refresh_chart_cache();
    app.switch_chart_view(ChartView::Breakdown);
    let mut terminal = Terminal::new(TestBackend::new(20, 6)).unwrap();
    for (key, label) in [(KeyCode::Home, "No matching"), (KeyCode::End, "Codex 5h")] {
        app.handle_charts_key(KeyEvent::new(key, KeyModifiers::NONE));
        terminal
            .draw(|frame| app.render_charts(frame, frame.area(), 0, 0, true))
            .unwrap();
        let text = buffer_to_text(terminal.backend().buffer());
        assert!(text.contains(label), "{text}");
    }
    app.switch_chart_view(ChartView::Trends);
    let buffer = render_to_buffer(&mut app, 120, 36);
    assert!(buffer_to_text(&buffer).contains("No matching activity"));
    let (x, y) = text_position(&buffer, "[F Filters]").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    for action in [
        ChartPickerAction::Group(ChartsSetFilterKind::Model),
        ChartPickerAction::Reset,
        ChartPickerAction::Apply,
    ] {
        render_to_buffer(&mut app, 120, 36);
        let hit = popover_hit(
            &app,
            |kind| matches!(kind,PopoverHitKind::ChartPickerAction(a) if *a==action),
        );
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    }
    let text = render_to_text(&mut app, 140, 36);
    assert!(
        text.contains("Cost ?") && text.contains("666 unpriced tokens"),
        "{text}"
    );
}

#[test]
fn charts_mouse_drill_down_survives_refresh_and_opens_output() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "yesterday", TaskStatus::Completed);
    run.metadata.steps[0].completed_at = Some(OffsetDateTime::now_utc() - time::Duration::DAY);
    let id = run.metadata.id;
    app.recent_tasks = vec![
        run,
        dashboard_recent_task(&root, "today", TaskStatus::Completed),
    ];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    let press =
        |app: &mut TuiApp, code| app.handle_charts_key(KeyEvent::new(code, KeyModifiers::NONE));
    render_to_buffer(&mut app, 130, 40);
    let area = app
        .layout
        .main_content_hits
        .iter()
        .find(|hit| matches!(hit.kind, MainContentHitKind::ChartRow(5)))
        .unwrap()
        .area;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        area.x,
        area.y,
    ));
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, area.x, area.y));
    assert!(render_to_text(&mut app, 130, 40).contains("so far"));
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, area.x, area.y));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.charts.nav.view, ChartView::Tasks);
    let before = app.charts.clone();
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Char(' '));
    app.publish_charts(1, Ok(Box::new(before)));
    assert!(app.charts.picker.is_some());
    press(&mut app, KeyCode::Esc);
    let text = render_to_text(&mut app, 130, 40);
    assert!(
        text.contains("yesterday") && !text.contains("today"),
        "{text}"
    );
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.charts.nav.view, ChartView::Trends);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert!(matches!(active_tab_kind(&app), Some(MainTabKind::Task(tab)) if tab.task_id==id));
    app.open_core_tab(MainView::Charts);
    press(&mut app, KeyCode::Char('3'));
    let text = render_to_text(&mut app, 130, 40);
    assert!(
        text.contains("today") && text.contains("yesterday"),
        "{text}"
    );
    app.publish_charts(2, Err("scan interrupted".into()));
    let text = render_to_text(&mut app, 130, 40);
    assert!(
        text.contains("Refresh failed") && text.contains("yesterday"),
        "{text}"
    );
    let (app_tx, log_tx) = test_channels();
    let _guard = super::super::guarded_fs::forbid_io();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.chart_generation.is_none());
}

#[test]
fn charts_render_uses_warmed_loc_cache_without_rereading_patch() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let run = dashboard_recent_task(&root, "chart-workflow", TaskStatus::Completed);
    write_dashboard_final_patch_text(&run, &large_added_lines_patch(42));
    app.recent_tasks = vec![run];

    reset_chart_loc_load_count();
    app.refresh_chart_cache();
    assert_eq!(chart_loc_load_count(), 1);

    app.open_core_tab(MainView::Charts);
    render_to_text(&mut app, 130, 56);
    render_to_text(&mut app, 130, 56);

    assert_eq!(chart_loc_load_count(), 1);
}

#[test]
fn charts_quality_metrics_render_na_rates_when_source_loc_unavailable() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "chart-workflow", TaskStatus::Completed);
    run.metadata.labels = vec!["defect".to_owned()];
    app.recent_tasks = vec![run];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.switch_chart_view(ChartView::Code);

    let text = render_to_text(&mut app, 130, 56);

    assert!(text.contains("Project-wide denominator"), "{text}");
    assert!(text.contains("Defect density   n/a  defects 1"), "{text}");
    assert!(text.contains("Code churn       n/a"), "{text}");
}

#[test]
fn charts_skip_subtask_group_parent_metrics_but_keep_child_tasks() {
    let (_temp, root) = temp_root();
    let (mut parent, _first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    parent.metadata.steps = vec![dashboard_priced_step(
        "parent",
        Some(HarnessKind::Codex),
        "gpt-5",
        StepUsageMetrics {
            tokens_read: 9_000,
            ..StepUsageMetrics::default()
        },
    )];
    second.metadata.steps = vec![dashboard_priced_step(
        "child",
        Some(HarnessKind::Codex),
        "gpt-5",
        StepUsageMetrics {
            tokens_read: 300,
            tokens_written: 20,
            ..StepUsageMetrics::default()
        },
    )];

    let aggregate = aggregate_charts_for_test(
        &[parent, second.clone()],
        &ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        },
        OffsetDateTime::now_utc(),
    );

    assert_eq!(aggregate.tasks.len(), 1);
    assert_eq!(aggregate.tasks[0].task_id, second.metadata.id);
    assert_eq!(aggregate.totals.usage.tokens_read, 300);
    assert_eq!(aggregate.totals.usage.tokens_written, 20);
}

#[test]
fn charts_limit_estimates_are_global_dollar_only_kpis() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let mut run = completed_priced_limit_history_task(
        &root,
        "chart-limit-workflow",
        now - time::Duration::minutes(15),
        1,
    );
    run.metadata.steps[0].id = "implement".to_owned();
    let limits = vec![codex_available_limit_entry(
        50.0,
        25.0,
        Some((now + time::Duration::hours(1)).unix_timestamp()),
        Some((now + time::Duration::days(2)).unix_timestamp()),
    )];
    publish_zero_baseline(&mut app, &limits);
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.switch_chart_view(ChartView::Breakdown);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 150, 56);
            assert!(
                text.contains("Limits  Codex 5h collecting data wk collecting data"),
                "{text}"
            );
        }
    }
    app.recent_tasks = vec![run];
    let mut partial = limits.clone();
    let HarnessLimitStatus::CodexUsage(details, _) = &mut partial[0].status else {
        unreachable!()
    };
    details
        .windows
        .retain(|window| window.duration_mins == CODEX_FIVE_HOUR_WINDOW_MINS);
    publish_usage_limits(&mut app, partial);
    {
        let _guard = super::super::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 150, 56);
        assert!(
            text.contains("Limits  Codex 5h ~$3.50 wk collecting data"),
            "{text}"
        );
    }
    publish_usage_limits(&mut app, limits);
    app.recent_tasks
        .push(completed_priced_limit_history_task(&root, "later", now, 1));
    app.charts
        .filters
        .workflows
        .insert("filtered-out".to_owned());
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.switch_chart_view(ChartView::Breakdown);

    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 150, 56);
    let row = row_containing(&buffer, "Limits  Codex").expect("limits KPI row");
    let row_text = buffer_row_text(&buffer, row, 0, 150);

    assert!(row_text.contains("Limits  Codex 5h ~$3.50 wk ~$7.00"));
    assert!(!row_text.contains('%'), "{row_text}");
}

#[test]
fn charts_model_labels_select_and_filter_by_original_id() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "wf", TaskStatus::Completed);
    let step = |id, model, tokens_read| {
        dashboard_priced_step(
            id,
            Some(HarnessKind::Codex),
            model,
            StepUsageMetrics {
                tokens_read,
                ..Default::default()
            },
        )
    };
    run.metadata.steps = vec![
        step("plan", "GPT 5.5", 1),
        step("implement", "gpt-5.5", 2),
        step("review", "gpt-6.3-astra", 4),
    ];
    app.recent_tasks = vec![run];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.activate_charts_filter(ChartsFilterKind::Model);
    let text = render_to_text(&mut app, 110, 40);
    for label in ["GPT 5.5", "gpt-5.5", "Astra 6.3"] {
        assert!(text.contains(&format!("[ ] {label}")), "{text}");
    }
    assert!(!text.contains("gpt-6.3-astra"));
    let astra = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ChartsPickerEntry(2))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        astra.area.x,
        astra.area.y,
    ));
    let text = render_to_text(&mut app, 110, 40);
    assert!(text.contains("[x] Astra 6.3"), "{text}");
    assert!(text.contains("[ ] gpt-5.5"), "{text}");
    app.chart_picker_action(ChartPickerAction::Apply);
    assert!(render_to_text(&mut app, 110, 40).contains("Model Astra 6.3"));
    assert!(
        load_tui_state(&root)
            .0
            .charts
            .models
            .contains("gpt-6.3-astra")
    );
    assert_eq!(
        app.charts
            .cached_aggregation()
            .unwrap()
            .totals
            .usage
            .tokens_read,
        4
    );

    app.activate_charts_filter(ChartsFilterKind::Model);
    app.toggle_chart_picker_row(2);
    app.toggle_chart_picker_row(1);
    app.chart_picker_action(ChartPickerAction::Apply);
    assert!(render_to_text(&mut app, 110, 40).contains("Model gpt-5.5"));
    assert_eq!(
        app.charts
            .cached_aggregation()
            .unwrap()
            .totals
            .usage
            .tokens_read,
        2
    );
}

#[test]
fn charts_model_summary_clicks_follow_rendered_filter_widths() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.charts.filters.models.insert("gpt-5.5".into());
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    let buffer = render_to_buffer(&mut app, 110, 40);
    let (x, y) = text_position(&buffer, "Model 5.5").unwrap();
    for column in [x, x + 8] {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), column, y));
        assert_eq!(
            app.charts.picker.take().unwrap().filter,
            ChartsSetFilterKind::Model
        );
    }
}

#[test]
fn charts_model_picker_includes_missing_saved_ids_only_for_collision_detection() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.charts.filters.models.insert("GPT 5.5".into());
    app.persist_tui_state();
    drop(app);

    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "wf", TaskStatus::Completed);
    run.metadata.steps = vec![dashboard_priced_step(
        "plan",
        Some(HarnessKind::Codex),
        "gpt-5.5",
        StepUsageMetrics {
            tokens_read: 7,
            ..Default::default()
        },
    )];
    app.recent_tasks = vec![run];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.activate_charts_filter(ChartsFilterKind::Model);
    let text = render_to_text(&mut app, 110, 40);
    assert!(text.contains("Model GPT 5.5"), "{text}");
    assert!(text.contains("[ ] gpt-5.5"), "{text}");
    assert!(!text.contains("[x] GPT 5.5"), "{text}");
    let usage = |app: &TuiApp| app.charts.cached_aggregation().unwrap().totals.usage;
    assert_eq!(usage(&app).tokens_read, 0);

    app.handle_charts_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    let text = render_to_text(&mut app, 110, 40);
    assert!(text.contains("[ ] 5.5"), "{text}");
    assert_eq!(usage(&app).tokens_read, 0);
    app.chart_picker_action(ChartPickerAction::Apply);
    assert_eq!(usage(&app).tokens_read, 7);
}

#[test]
fn charts_model_picker_clicks_follow_keyboard_scrolling() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let mut run = dashboard_recent_task(&root, "wf", TaskStatus::Completed);
    run.metadata.steps = (10..30)
        .map(|minor| {
            dashboard_priced_step(
                &format!("step-{minor}"),
                Some(HarnessKind::Codex),
                &format!("gpt-7.{minor}-astra"),
                StepUsageMetrics::default(),
            )
        })
        .collect();
    app.recent_tasks = vec![run];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    app.activate_charts_filter(ChartsFilterKind::Model);
    for _ in 0..19 {
        app.handle_charts_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    }
    let buffer = render_to_buffer(&mut app, 70, 15);
    let (x, y) = text_position(&buffer, "Astra 7.28").unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    app.chart_picker_action(ChartPickerAction::Apply);
    assert_eq!(
        app.charts.filters.models,
        BTreeSet::from(["gpt-7.28-astra".into()])
    );
}

#[test]
fn charts_pickers_keep_keyboard_focus_and_reset_only_the_draft() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.recent_tasks = vec![dashboard_recent_task(&root, "wf", TaskStatus::Completed)];
    app.charts.filters.workflows.insert("wf".into());
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);
    let press = |app: &mut TuiApp, code, modifiers| {
        app.handle_key(KeyEvent::new(code, modifiers), &app_tx, &log_tx)
            .unwrap();
    };
    for picker in ['t', 'f'] {
        press(&mut app, KeyCode::Char(picker), KeyModifiers::NONE);
        for key in [KeyCode::Tab, KeyCode::BackTab] {
            press(&mut app, key, KeyModifiers::CONTROL);
            assert_eq!(app.active_core_view(), Some(MainView::Charts));
            assert!(app.charts.picker.is_some());
        }
        if picker == 'f' {
            assert!(render_to_text(&mut app, 100, 30).contains("[x] wf"));
            press(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
            assert!(render_to_text(&mut app, 100, 30).contains("[ ] wf"));
            press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
            assert!(render_to_text(&mut app, 100, 30).contains("[x] wf"));
            press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
        }
        press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.charts.picker.is_none());
        assert!(app.charts.filters.workflows.contains("wf"));
    }
    press(&mut app, KeyCode::Tab, KeyModifiers::CONTROL);
    assert_ne!(app.active_core_view(), Some(MainView::Charts));
}

#[test]
fn charts_filters_support_keyboard_mouse_and_persisted_state() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.recent_tasks = vec![dashboard_recent_task(&root, "wf-a", TaskStatus::Completed)];
    app.refresh_chart_cache();
    app.open_core_tab(MainView::Charts);

    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    for key in [
        KeyCode::Char('t'),
        KeyCode::Down,
        KeyCode::Enter,
        KeyCode::Char('f'),
        KeyCode::Char(' '),
    ] {
        press(&mut app, key);
    }
    assert_eq!(app.charts.filters.time, ChartsTimeFilter::Last30d);
    assert!(app.charts.filters.workflows.is_empty());
    press(&mut app, KeyCode::Esc);
    assert!(app.charts.filters.workflows.is_empty());
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Tab);
    assert_eq!(
        app.charts.picker.as_ref().unwrap().filter,
        ChartsSetFilterKind::Status
    );
    render_to_text(&mut app, 130, 50);
    let hit = popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::ChartsPickerEntry(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert!(app.charts.filters.statuses.is_empty());
    press(&mut app, KeyCode::Enter);
    let restored = test_app(root);
    assert_eq!(restored.charts.filters.time, ChartsTimeFilter::Last30d);
    assert!(restored.charts.filters.workflows.contains("wf-a"));
    assert!(restored.charts.filters.statuses.contains("completed"));
    assert_eq!(restored.charts.nav.view, ChartView::Trends);
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.charts.nav.view, ChartView::Breakdown);
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.charts.nav.view, ChartView::Trends);
}
