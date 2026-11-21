use super::*;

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
            ),
        }];
    };
    seed(&mut app);
    app.harness_limits_warning = Some("wrapped warning ".repeat(15));
    open_harness_limits_overlay_for_test(&mut app, 52, 10);
    assert!(app.layout.banked_reset_hits.is_empty());
    key(&mut app, KeyCode::End);
    render_to_text(&mut app, 52, 10);
    let hit = app.layout.banked_reset_hits[0];
    click(&mut app, hit.right(), hit.y);
    assert!(!app.confirming_banked_reset());
    click(&mut app, hit.x, hit.y);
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

    for changed in [snapshot(94, "first"), snapshot(95, "new")] {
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
        assert_eq!(
            app.harness_limits[0].status,
            HarnessLimitStatus::CodexUsage(parse_codex_rate_limit_payload(&changed).unwrap())
        );
    }
    let requests = || -> Vec<serde_json::Value> {
        fs::read_to_string(root.join("requests.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    assert_eq!(requests().len(), 2);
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
        assert_eq!(
            app.harness_limits[0].status,
            HarnessLimitStatus::CodexUsage(parse_codex_rate_limit_payload(refreshed).unwrap())
        );
        assert!(
            app.banked_reset_message
                .as_deref()
                .unwrap()
                .contains(expected)
        );
        assert_eq!(app.banked_reset_choice().is_ok(), outcome == "rejected");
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
fn banked_reset_keyboard_reviews_non_expiring_credit_and_explains_disabled_action() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let entry = app.palette_entries("Harness Limits").pop().unwrap();
    app.execute_palette_entry(entry, &tx);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains(BANKED_RESET_BUTTON));
    assert!(text.contains("Weekly allowance is unknown"));
    assert!(app.layout.banked_reset_hits.is_empty());
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    key(&mut app, KeyCode::Enter);
    assert!(!app.confirming_banked_reset());
    let payload = json!({
        "rateLimits": {"secondary": {"windowDurationMins": 10080, "usedPercent": 95.25}},
        "rateLimitResetCredits":{"availableCount":1, "credits":[
            {"id":"forever","status":"available","resetType":"codexRateLimits","expiresAt":null}
        ]}
    });
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::CodexUsage(parse_codex_rate_limit_payload(&payload).unwrap()),
    }];
    key(&mut app, KeyCode::Enter);
    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("4.75%") && text.contains("does not expire"));
    key(&mut app, KeyCode::Esc);
    assert!(!app.confirming_banked_reset());
    assert!(!app.harness_limits_pending);
}
