use super::*;

#[test]
fn harness_limits_banked_reset_tracks_balance_in_both_dialogs() {
    let refresh = |app: &mut TuiApp, count: Option<u64>| {
        let generation = app.begin_harness_limits_refresh();
        // Keep the same dated credit even when the reported count drops to zero.
        let limits = parse_codex_rate_limit_payload(&json!({
            "rateLimits": {"secondary": {"windowDurationMins": 10080, "usedPercent": 95}},
            "rateLimitResetCredits": {"availableCount": count, "credits": [{
                "id": "first", "status": "available", "resetType": "codexRateLimits",
                "expiresAt": 4102444800_i64
            }]}
        }))
        .unwrap();
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
            generation,
            HarnessLimitsRefresh {
                entries: Some(vec![HarnessLimitEntry {
                    harness: HarnessKind::Codex,
                    status: HarnessLimitStatus::CodexUsage(limits, 1_700_000_000),
                }]),
                warning: None,
            },
        )));
    };
    for (view, outcome) in [
        (LimitsView::Codex, "Reset applied."),
        (LimitsView::Overview, "Reset request rejected."),
    ] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        let enter = |app: &mut TuiApp| {
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        };
        app.open_limits_view(Rect::default(), view);
        refresh(&mut app, None);
        let button_row = "Reset Credits  [ Use banked reset ]";
        let buffer = render_to_buffer(&mut app, 100, 30);
        assert_eq!(
            buffer_fragment_style(&buffer, button_row, BANKED_RESET_BUTTON),
            (app.palette.muted, Modifier::empty())
        );
        assert!(app.layout.banked_reset_hits.is_empty());
        enter(&mut app);
        assert!(!app.confirming_banked_reset());

        refresh(&mut app, Some(1));
        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains(button_row) && text.contains("  expires "));
        assert_eq!(app.layout.banked_reset_hits.len(), 1);
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::BankedResetOutcome {
            message: outcome.to_owned(),
            applied: view == LimitsView::Codex,
        }));
        refresh(&mut app, Some(0));
        let buffer = render_to_buffer(&mut app, 100, 30);
        let heading = "No Reset Credits";
        let style = buffer_fragment_style(&buffer, heading, heading);
        let codex_style = buffer_fragment_style(&buffer, "Codex Usage", "Codex Usage");
        assert_eq!(style, codex_style);
        assert_eq!(style.0, app.palette.accent);
        assert!(style.1.contains(Modifier::BOLD));
        let row = row_containing(&buffer, heading).unwrap();
        assert_eq!(row_containing(&buffer, outcome), Some(row + 1));
        let text = buffer_to_text(&buffer);
        assert!(!text.contains("Use banked reset"));
        assert!(!text.contains("  expires "));
        assert!(app.layout.banked_reset_hits.is_empty());
        enter(&mut app);
        assert!(!app.confirming_banked_reset());

        refresh(&mut app, Some(1));
        let buffer = render_to_buffer(&mut app, 100, 30);
        let (x, y) = buffer_fragment_position(&buffer, button_row, BANKED_RESET_BUTTON);
        let button = Rect::new(x, y, BANKED_RESET_BUTTON.len() as u16, 1);
        assert_eq!(app.layout.banked_reset_hits, [button]);
        assert_button_focused(&buffer, &app, button);
        enter(&mut app);
        assert!(render_to_text(&mut app, 100, 30).contains("Use one banked reset?"));
        refresh(&mut app, Some(0));
        assert!(render_to_text(&mut app, 100, 30).contains("Use one banked reset?"));
        assert!(app.confirming_banked_reset());
    }
}

#[tokio::test]
async fn harness_limits_banked_reset_confirms_rechecks_and_refreshes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("banked-reset");
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    let click = |app: &mut TuiApp, x, y| {
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), x, y),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    };
    let snapshot = |used, id| {
        json!({
            "rateLimits": {"primary": {"usedPercent": used, "windowDurationMins": 10080}},
            "rateLimitResetCredits": {"availableCount": 2, "credits": [
                {"id": "never", "resetType": "codexRateLimits", "status":"available","expiresAt":null},
                {"id": id, "resetType": "codexRateLimits", "status":"available","expiresAt":4102444800_i64}
            ]}
        })
    };
    let initial = snapshot(95, "first");
    let seed = |app: &mut TuiApp| {
        app.harness_limits = vec![HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(
                parse_codex_rate_limit_payload(&initial).unwrap(),
                0,
            ),
        }];
    };
    seed(&mut app);
    app.harness_limits_warning = Some("wrapped warning ".repeat(15));
    open_harness_limits_overlay_for_test(&mut app, 32, 10);
    assert!(app.layout.banked_reset_hits.is_empty());
    key(&mut app, KeyCode::End);
    let buffer = render_to_buffer(&mut app, 32, 10);
    let hits = app.layout.banked_reset_hits.clone();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[1].y, hits[0].y + 1);
    let fragments: Vec<_> = hits
        .iter()
        .map(|hit| buffer_area_text(&buffer, *hit))
        .collect();
    assert_eq!(fragments.join(" "), BANKED_RESET_BUTTON);
    for label in ["Reset Credits", "expires "] {
        let (x, y) = buffer_fragment_position(&buffer, label, label);
        click(&mut app, x, y);
        assert!(!app.confirming_banked_reset());
    }
    click(&mut app, hits[0].x - 1, hits[0].y);
    assert!(!app.confirming_banked_reset());
    click(&mut app, hits[1].right(), hits[1].y);
    assert!(!app.confirming_banked_reset());
    click(&mut app, hits[0].x, hits[0].y);
    assert!(app.confirming_banked_reset());
    key(&mut app, KeyCode::Esc);
    click(&mut app, hits[1].x, hits[1].y);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("5.00%") && text.contains("2100-01-01"));
    let cancel = app
        .harness_limits_overlay
        .as_ref()
        .unwrap()
        .confirmation
        .as_ref()
        .unwrap()
        .hits
        .iter()
        .find(|hit| hit.button == ConfirmationButton::Cancel)
        .unwrap()
        .area;
    click(&mut app, cancel.x, cancel.y);
    assert!(!app.confirming_banked_reset());
    assert!(!root.join("requests.jsonl").exists());

    fs::write(root.join("limits.json"), initial.to_string()).unwrap();
    fs::write(
        root.join("updated.json"),
        snapshot(0, "remaining").to_string(),
    )
    .unwrap();
    fs::write(root.join("outcome.json"), r#"{"outcome":"reset"}"#).unwrap();
    let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    handle_terminal_event_batch_direct(
        &mut app,
        &app_tx,
        &log_tx,
        vec![enter.clone(), enter],
        Instant::now(),
    )
    .unwrap();
    assert!(app.confirming_banked_reset());
    assert!(!app.harness_limits_pending);
    assert!(!root.join("requests.jsonl").exists());
    app.focus_pane = FocusPane::Composer;
    app.handle_paste("pasted behind confirmation").unwrap();
    assert!(app.composer.prompt.is_empty());

    // The button rectangles must match visible labels, even when the expiry needs scrolling.
    for height in [8, 7] {
        render_to_text(&mut app, 32, height);
        key(&mut app, KeyCode::End);
        let buffer = render_to_buffer(&mut app, 32, height);
        let hits = &app
            .harness_limits_overlay
            .as_ref()
            .unwrap()
            .confirmation
            .as_ref()
            .unwrap()
            .hits;
        assert_eq!(hits.len(), 2);
        for hit in hits {
            let label = match hit.button {
                ConfirmationButton::Confirm => "[ Confirm ]",
                ConfirmationButton::Cancel => "[ Cancel ]",
            };
            assert_eq!(
                buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width),
                label
            );
        }
        let expiry_y = (0..height)
            .find(|&y| buffer_row_text(&buffer, y, 0, 32).contains("2100-01-01"))
            .unwrap();
        let confirm_x = hits[0].area.x;
        click(&mut app, confirm_x, expiry_y);
        assert!(app.confirming_banked_reset());
        assert!(!app.harness_limits_pending);
    }
    key(&mut app, KeyCode::Enter);
    assert!(
        !app.confirming_banked_reset(),
        "Cancel is initially focused"
    );

    let busy = crate::codex_process_pool::CodexProcessPool::global()
        .borrow(&root)
        .await
        .unwrap();
    tokio::time::pause();
    app.harness_limits.clear();
    let generation = app.begin_harness_limits_refresh();
    let refresh = refresh_harness_limits(root.clone(), true).await;
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        generation, refresh,
    )));
    assert!(!app.harness_limits_pending);
    assert!(matches!(
        app.harness_limits[0].status,
        HarnessLimitStatus::Error { .. }
    ));
    seed(&mut app);
    key(&mut app, KeyCode::Enter);
    assert!(app.confirming_banked_reset());
    let start = tokio::time::Instant::now();
    app.finish_banked_reset_confirmation(ConfirmationButton::Confirm, &app_tx);
    receive_banked_reset_update(&mut app, &mut app_rx).await;
    let timeout = crate::rate_limits::CODEX_LIMITS_TIMEOUT;
    assert!((timeout..timeout + Duration::from_secs(1)).contains(&start.elapsed()));
    assert!(matches!(
        app.harness_limits[0].status,
        HarnessLimitStatus::Stale(_, 0, _)
    ));
    tokio::time::resume();
    drop(busy);
    assert!(!root.join("requests.jsonl").exists());

    let mut empty = initial.clone();
    empty["rateLimitResetCredits"] = json!({"availableCount": 0, "credits": []});
    for changed in [snapshot(94, "first"), snapshot(95, "new"), empty] {
        seed(&mut app);
        key(&mut app, KeyCode::Enter);
        assert!(app.confirming_banked_reset());
        fs::write(root.join("limits.json"), changed.to_string()).unwrap();
        render_to_text(&mut app, 100, 20);
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Enter);
        receive_banked_reset_update(&mut app, &mut app_rx).await;
        assert!(
            app.banked_reset_message
                .as_deref()
                .unwrap()
                .contains("changed")
        );
        assert!(
            matches!(&app.harness_limits[0].status, HarnessLimitStatus::CodexUsage(details, _) if *details == parse_codex_rate_limit_payload(&changed).unwrap())
        );
    }
    let requests = || -> Vec<serde_json::Value> {
        fs::read_to_string(root.join("requests.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    assert_eq!(requests().len(), 3);
    let mut keys = BTreeSet::new();
    for (outcome, expected) in [
        ("reset", "Reset applied"),
        ("nothingToReset", "No rate-limit window"),
        ("noCredit", "no available reset credit"),
        ("alreadyRedeemed", "already redeemed"),
        ("rejected", "Reset request rejected"),
        ("disconnect", "outcome is unknown"),
        ("timeout", "outcome is unknown"),
    ] {
        seed(&mut app);
        let mut updated = snapshot(0, "remaining");
        updated["rateLimitResetCredits"]["availableCount"] = json!(1);
        updated["rateLimitResetCredits"]["credits"]
            .as_array_mut()
            .unwrap()
            .pop();
        fs::write(root.join("limits.json"), initial.to_string()).unwrap();
        fs::write(root.join("updated.json"), updated.to_string()).unwrap();
        let reply = if matches!(outcome, "timeout" | "disconnect" | "rejected") {
            outcome.to_owned()
        } else {
            json!({"outcome":outcome}).to_string()
        };
        fs::write(root.join("outcome.json"), reply).unwrap();
        key(&mut app, KeyCode::Enter);
        render_to_text(&mut app, 100, 20);
        let confirm = app
            .harness_limits_overlay
            .as_ref()
            .unwrap()
            .confirmation
            .as_ref()
            .unwrap()
            .hits
            .iter()
            .find(|hit| hit.button == ConfirmationButton::Confirm)
            .unwrap()
            .area;
        let before = requests().len();
        click(&mut app, confirm.x, confirm.y);
        key(&mut app, KeyCode::Enter);
        assert!(!app.confirming_banked_reset());
        assert!(app.harness_limits_pending);
        receive_banked_reset_update(&mut app, &mut app_rx).await;
        let requests = requests();
        let attempt = &requests[before..];
        assert_eq!(attempt.len(), 3);
        assert_eq!(attempt[0]["method"], "account/rateLimits/read");
        assert_eq!(attempt[1]["method"], "account/rateLimitResetCredit/consume");
        assert_eq!(attempt[1]["params"]["creditId"], "first");
        assert!(
            keys.insert(
                uuid::Uuid::parse_str(attempt[1]["params"]["idempotencyKey"].as_str().unwrap())
                    .unwrap()
            )
        );
        assert_eq!(attempt[2]["method"], "account/rateLimits/read");
        let refreshed = if outcome == "rejected" {
            &initial
        } else {
            &updated
        };
        assert!(
            matches!(&app.harness_limits[0].status, HarnessLimitStatus::CodexUsage(details, _) if *details == parse_codex_rate_limit_payload(refreshed).unwrap())
        );
        assert!(
            app.banked_reset_message
                .as_deref()
                .unwrap()
                .contains(expected)
        );
        assert_eq!(app.banked_reset_choice().is_ok(), outcome == "rejected");
        if outcome == "reset" {
            let buffer = render_to_buffer(&mut app, 100, 30);
            let row = row_containing(&buffer, "Reset Credits  [ Use banked reset ]").unwrap();
            assert!(row_containing(&buffer, expected).unwrap() > row);
        }
    }
}

async fn receive_banked_reset_update(
    app: &mut TuiApp,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
) {
    tokio::time::timeout(Duration::from_secs(30), async {
        // A scheduled read that began during confirmation can arrive after submission.
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
            app.harness_limits_generation - 1,
            HarnessLimitsRefresh {
                entries: Some(vec![]),
                warning: None,
            },
        )));
        assert!(app.harness_limits_pending);
        let message = rx.recv().await.unwrap();
        app.handle_tui_message(message);
        assert!(app.harness_limits_pending);
        assert!(app.banked_reset_choice().is_err());
        app.handle_tui_message(rx.recv().await.unwrap());
        assert!(!app.harness_limits_pending);
    })
    .await
    .expect("reset outcome and fresh limits");
}

#[test]
fn harness_limits_banked_reset_styles_eligibility_and_reviews_non_expiring_credit() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let entry = app
        .palette_entries("Harness Limits")
        .into_iter()
        .find(|entry| entry.label == "Harness Limits")
        .unwrap();
    app.execute_palette_entry(entry, &tx);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("Reset Credits  [ Use banked reset ]"));
    assert!(!text.contains("Weekly allowance is unknown"));
    assert!(app.layout.banked_reset_hits.is_empty());
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    key(&mut app, KeyCode::Enter);
    assert!(!app.confirming_banked_reset());
    let mut payload = json!({
        "rateLimits": {"secondary": {"windowDurationMins": 10080, "usedPercent": 94.999}},
        "rateLimitResetCredits":{"availableCount":1, "credits":[
            {"id":"forever","status":"available","resetType":"codexRateLimits","expiresAt":null}
        ]}
    });
    let entry = |payload: &serde_json::Value| HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::CodexUsage(parse_codex_rate_limit_payload(payload).unwrap(), 0),
    };
    app.harness_limits = vec![entry(&payload)];
    let row = "Reset Credits  [ Use banked reset ]";
    let buffer = render_to_buffer(&mut app, 100, 20);
    assert_eq!(
        buffer_fragment_style(&buffer, row, BANKED_RESET_BUTTON),
        (app.palette.muted, Modifier::empty())
    );
    assert!(!buffer_to_text(&buffer).contains("Weekly allowance is above 5%."));
    assert!(app.layout.banked_reset_hits.is_empty());
    key(&mut app, KeyCode::Enter);
    assert!(!app.confirming_banked_reset());

    payload["rateLimits"]["secondary"]["usedPercent"] = json!(95);
    app.harness_limits = vec![entry(&payload)];
    let buffer = render_to_buffer(&mut app, 100, 20);
    let (x, y) = buffer_fragment_position(&buffer, row, BANKED_RESET_BUTTON);
    let button = Rect::new(x, y, BANKED_RESET_BUTTON.len() as u16, 1);
    assert_eq!(app.layout.banked_reset_hits, [button]);
    assert_button_focused(&buffer, &app, button);
    let popup = app.harness_limits_overlay.as_ref().unwrap().area.unwrap();
    assert!(!buffer_area_text(&buffer, popup).contains("Enter"));
    payload["rateLimits"]["secondary"]["usedPercent"] = json!(95.25);
    app.harness_limits = vec![entry(&payload)];
    key(&mut app, KeyCode::Enter);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("4.75%") && text.contains("does not expire"));
    key(&mut app, KeyCode::Esc);
    assert!(!app.confirming_banked_reset());
    assert!(!app.harness_limits_pending);
}

#[test]
fn harness_limits_overview_enter_requires_current_visible_reset_button() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let limits = parse_codex_rate_limit_payload(&json!({
        "rateLimits": {"secondary": {"windowDurationMins": 10080, "usedPercent": 95}},
        "rateLimitResetCredits": {"availableCount": 1, "credits": [{
            "id": "first", "status": "available", "resetType": "codexRateLimits",
            "expiresAt": null
        }]}
    }))
    .unwrap();
    publish_usage_limits(
        &mut app,
        vec![HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(limits, 1_700_000_000),
        }],
    );
    assert!(app.banked_reset_choice().is_ok());
    let batch = |app: &mut TuiApp, events| {
        handle_terminal_event_batch_direct(app, &tx, &logs, events, Instant::now()).unwrap();
    };
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let enter = || key(KeyCode::Enter);
    app.writer = Some(WorkspaceWriter::start(app.state_dir.clone()));
    let guard = crate::tui::guarded_fs::forbid_io();
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    batch(&mut app, vec![enter()]);
    assert!(!app.confirming_banked_reset());
    render_to_text(&mut app, 60, 10);
    let hit = app.layout.banked_reset_hits[0];
    batch(&mut app, vec![key(KeyCode::End), enter()]);
    assert!(app.layout.banked_reset_hits.is_empty());
    assert!(!app.confirming_banked_reset());
    // Reflow preserves the top logical row. End now targets the narrower layout.
    render_to_text(&mut app, 32, 8);
    batch(&mut app, vec![key(KeyCode::End), enter()]);
    assert!(!app.confirming_banked_reset());
    let text = render_to_text(&mut app, 32, 8);
    assert!(text.contains("OpenCode"), "{text}");
    assert!(app.layout.banked_reset_hits.is_empty());
    batch(&mut app, vec![enter(), key(KeyCode::Home), enter()]);
    assert!(!app.confirming_banked_reset());
    render_to_text(&mut app, 60, 10);
    assert!(!app.layout.banked_reset_hits.is_empty());
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, hit.x, hit.y));
    assert!(app.layout.banked_reset_hits.is_empty());
    batch(&mut app, vec![enter(), key(KeyCode::Home)]);
    assert!(!app.confirming_banked_reset());
    render_to_text(&mut app, 100, 40);
    batch(&mut app, vec![Event::Resize(32, 6), enter()]);
    assert!(!app.confirming_banked_reset());
    render_to_text(&mut app, 100, 40);
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    batch(&mut app, vec![enter()]);
    assert!(!app.confirming_banked_reset());
    render_to_text(&mut app, 100, 40);
    batch(&mut app, vec![enter(), key(KeyCode::Tab), enter()]);
    assert!(app.confirming_banked_reset());
    assert!(!app.harness_limits_pending);
    app.open_limits_view(Rect::default(), LimitsView::Codex);
    batch(&mut app, vec![enter()]);
    assert!(app.confirming_banked_reset());
    drop(guard);
    app.flush_workspace_writer().unwrap();
}

#[test]
fn harness_limits_stale_and_expired_samples_block_even_pending_confirmation() {
    let (_temp, root) = temp_root();
    let (mut app, tx, _) = test_app_with_channels(root);
    let success =
        |reset| {
            HarnessLimitStatus::CodexUsage(parse_codex_rate_limit_payload(&json!({
        "rateLimits": {
            "primary": {"windowDurationMins": 300, "usedPercent": 25, "resetsAt": 14400},
            "secondary": {"windowDurationMins": 10080, "usedPercent": 95, "resetsAt": reset}
        },
        "rateLimitResetCredits": {"availableCount": 1, "credits": [{
            "id": "first", "status": "available", "resetType": "codexRateLimits",
            "expiresAt": 4102444800_i64
        }]}
    })).unwrap(), 0)
        };
    let publish = |app: &mut TuiApp, generation, status| {
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
            generation,
            HarnessLimitsRefresh {
                entries: Some(vec![HarnessLimitEntry {
                    harness: HarnessKind::Codex,
                    status,
                }]),
                warning: None,
            },
        )));
    };
    let failed = || HarnessLimitStatus::Error {
        message: "offline".into(),
    };
    let future = 4_102_444_800_i64;
    for view in [LimitsView::Codex, LimitsView::Overview] {
        app.open_limits_view(Rect::default(), view);
        let generation = app.begin_harness_limits_refresh();
        publish(&mut app, generation, success(future));
        publish(&mut app, generation - 1, failed());
        app.confirm_banked_reset();
        assert!(app.confirming_banked_reset());
        publish(&mut app, generation, failed());
        assert!(app.fresh_limit_windows.is_empty());
        assert!(app.banked_reset_choice().is_err());
        if view == LimitsView::Overview {
            render_to_text(&mut app, 120, 36);
            assert!(!app.confirming_banked_reset());
        } else {
            app.finish_banked_reset_confirmation(ConfirmationButton::Confirm, &tx);
        }
        assert!(!app.harness_limits_pending);
        let text = render_to_text(&mut app, 120, 36);
        assert!(
            text.contains("stale: sampled") && text.contains("offline"),
            "{text}"
        );
        assert!(app.layout.banked_reset_hits.is_empty());
        assert_eq!(
            harness_limits_footer(&app.harness_limits, false).unwrap().0,
            "Codex 5h reset wk 5% stale"
        );
        publish(&mut app, generation, success(future));
        assert!(app.banked_reset_choice().is_ok());
        app.confirm_banked_reset();
        assert!(app.confirming_banked_reset());
        publish(&mut app, generation, success(200));
        assert!(app.banked_reset_choice().is_err());
        if view == LimitsView::Overview {
            app.finish_banked_reset_confirmation(ConfirmationButton::Confirm, &tx);
        } else {
            render_to_text(&mut app, 120, 36);
            assert!(!app.confirming_banked_reset());
            assert!(app.layout.banked_reset_hits.is_empty());
        }
        assert!(!app.harness_limits_pending);
    }
}
