use super::*;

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
        assert_eq!(app.harness_limits_warning, None);
        assert!(
            !text.contains("warning: harness limits unavailable:"),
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

#[test]
fn harness_limits_codex_errors_hide_reset_credits_keep_outcome_and_bound_width() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    let long_message = "the provider credential was rejected before any usage window \
could be read from the remote service for this workspace account";
    let stale_status = || {
        let details = parse_codex_rate_limit_payload(&json!({
            "rateLimits": {
                "primary": {"windowDurationMins": 300, "usedPercent": 25, "resetsAt": 14400},
                "secondary": {"windowDurationMins": 10080, "usedPercent": 95, "resetsAt": 4102444800_i64}
            },
            "rateLimitResetCredits": {"availableCount": 1, "credits": [{
                "id": "first", "status": "available", "resetType": "codexRateLimits",
                "expiresAt": 4102444800_i64
            }]}
        }))
        .unwrap();
        HarnessLimitStatus::Stale(details, 0, long_message.to_owned())
    };
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    app.forgra_config
        .harnesses
        .enabled
        .push(HarnessKind::Copilot);
    for view in [LimitsView::Codex, LimitsView::Overview] {
        for status in [
            HarnessLimitStatus::Error {
                message: long_message.to_owned(),
            },
            stale_status(),
        ] {
            app.open_limits_view(Rect::default(), view);
            app.harness_limits_pending = false;
            app.harness_limits_warning = None;
            app.banked_reset_message = Some("Reset outcome kept after error.".to_owned());
            app.harness_limits = vec![HarnessLimitEntry {
                harness: HarnessKind::Codex,
                status,
            }];
            let buffer = render_to_buffer(&mut app, 140, 40);
            let text = buffer_to_text(&buffer);
            let popup = app.harness_limits_overlay.as_ref().unwrap().area.unwrap();
            let popup_text = buffer_area_text(&buffer, popup);
            assert!(
                !popup_text.contains("Reset Credits"),
                "{view:?}\n{popup_text}"
            );
            assert!(
                !popup_text.contains(BANKED_RESET_BUTTON),
                "{view:?}\n{popup_text}"
            );
            assert!(!popup_text.contains("expires"), "{view:?}\n{popup_text}");
            let message_index = popup_text.find("Reset outcome kept after error.").unwrap();
            let error_index = popup_text.find("error:").unwrap();
            assert!(error_index < message_index, "{view:?}\n{popup_text}");
            if view == LimitsView::Overview {
                let copilot_index = popup_text.find("Copilot").unwrap();
                assert!(message_index < copilot_index, "{popup_text}");
            }
            assert!(app.layout.banked_reset_hits.is_empty(), "{view:?}");
            if view == LimitsView::Codex {
                assert!(popup.width <= 62, "{popup:?}\n{text}");
            }
            key(&mut app, KeyCode::Enter);
            assert!(!app.confirming_banked_reset(), "{view:?}");
            app.banked_reset_message = None;
        }
    }
}
