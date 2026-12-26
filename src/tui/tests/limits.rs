use super::*;

#[test]
fn default_footer_renders_limits_flush_right() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.harness_limits_pending = true;

    let text = render_to_text(&mut app, 80, 10);
    let footer = text.lines().nth(9).unwrap();

    assert!(footer.ends_with("loading"));
    assert_eq!(footer.matches("worktrees").count(), 1);
    assert!(footer.find("worktrees 0/0").unwrap() < footer.find("loading").unwrap());
}

#[test]
fn harness_limits_footer_covers_loading_available_unavailable_and_error() {
    assert_eq!(
        harness_limits_footer(&[], true).unwrap(),
        ("Codex loading".to_owned(), FooterTone::Warning)
    );
    assert_eq!(harness_limits_footer(&[], false), None);

    let entries = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(4.4, 35.6, None, None, false),
    }];
    assert_eq!(
        harness_limits_footer(&entries, false).unwrap(),
        ("Codex 5h 96% wk 64%".to_owned(), FooterTone::Muted)
    );

    let warning = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(70.0, 10.0, None, None, false),
    }];
    assert_eq!(
        harness_limits_footer(&warning, false).unwrap().1,
        FooterTone::Warning
    );

    let error = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "boom".to_owned(),
        },
    }];
    assert_eq!(
        harness_limits_footer(&error, false).unwrap(),
        ("Codex unavailable".to_owned(), FooterTone::Error)
    );
}

#[test]
fn harness_limits_detail_lines_cover_statuses_and_relative_times() {
    let now = 1_700_000_000;
    let loading =
        harness_limits_detail_lines_at(&[], true, None, Some("provider read delayed"), now);
    assert!(loading.iter().any(|line| line == "refreshing"));
    assert!(loading.iter().any(|line| line == "loading harness limits"));
    assert!(
        loading
            .iter()
            .any(|line| line == "warning: provider read delayed")
    );

    let available_without_rate_limit = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(12.0, 34.0, None, None, false),
    }];
    let available_text =
        harness_limits_detail_lines_at(&available_without_rate_limit, false, None, None, now)
            .join("\n");
    assert!(!available_text.contains("Rate Limit Reached"));
    assert!(!available_text.contains("rate limit reached: yes"));
    assert!(!available_text.contains("rate limit reached: no"));

    let entries = vec![
        HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: codex_usage_status_with_reset_credits(
                42.0,
                73.0,
                Some(now + 95 * 60),
                None,
                true,
                Some(2),
            ),
        },
        HarnessLimitEntry {
            harness: HarnessKind::Antigravity,
            status: HarnessLimitStatus::Error {
                message: "credential lookup failed with full diagnostic".to_owned(),
            },
        },
    ];
    let text =
        harness_limits_detail_lines_at(&entries, false, Some(Duration::from_secs(125)), None, now)
            .join("\n");

    assert!(text.contains("Refreshed: 2m ago"));
    assert!(text.contains("Codex Usage\n  5h       0% left  resets in 1h 35m"));
    assert!(text.contains("  weekly   0% left  reset unavailable"));
    assert!(text.contains("  Rate Limit Reached\nReset Credits  [ Use banked reset ]"));
    assert!(!text.contains("rate limit reached: yes"));
    assert!(!text.contains("rate limit reached: no"));
    assert!(text.contains("Antigravity\n  error: credential lookup failed with full diagnostic"));
}

#[test]
fn harness_limits_detail_lines_show_reset_credit_expiry() {
    let now = time::macros::datetime!(2026-07-08 12:00 UTC).unix_timestamp();
    let past_expiry = time::macros::datetime!(2026-07-07 12:00 UTC).unix_timestamp();
    let first_future_expiry = time::macros::datetime!(2026-07-17 12:00 UTC).unix_timestamp();
    let second_future_expiry = time::macros::datetime!(2026-07-18 12:00 UTC).unix_timestamp();
    let entries = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status_with_reset_credit_expiry(
            12.0,
            34.0,
            None,
            None,
            false,
            Some(3),
            vec![past_expiry, first_future_expiry, second_future_expiry],
        ),
    }];

    let lines = harness_limits_detail_lines_at(&entries, false, None, None, now);
    let reset_credit_row = lines
        .iter()
        .position(|line| line.starts_with("Reset Credits"))
        .expect("reset-credit row");
    assert_eq!(
        &lines[reset_credit_row..],
        [
            "Reset Credits  [ Use banked reset ]".to_owned(),
            format!(
                "  expires {} (1d ago)",
                expected_reset_credit_expiry_date_text(past_expiry)
            ),
            format!(
                "  expires {} (in 9d)",
                expected_reset_credit_expiry_date_text(first_future_expiry)
            ),
            format!(
                "  expires {} (in 10d)",
                expected_reset_credit_expiry_date_text(second_future_expiry)
            ),
        ]
    );
    assert_eq!(
        harness_limits_footer(&entries, false).unwrap(),
        ("Codex 5h 88% wk 66%".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn harness_limits_detail_lines_hide_the_reset_button_only_for_known_empty_balances() {
    let now = time::macros::datetime!(2026-07-08 12:00 UTC).unix_timestamp();
    let with_button = "Reset Credits  [ Use banked reset ]";
    for (credits, expected) in [
        (json!({"availableCount": 0}), "No Reset Credits"),
        (json!({"credits": []}), "No Reset Credits"),
        (
            json!({"credits": [{"status": "redeemed"}]}),
            "No Reset Credits",
        ),
        (json!({"availableCount": 2, "credits": []}), with_button),
        (json!({"credits": [{}]}), with_button),
        (json!({}), with_button),
    ] {
        let limits = parse_codex_rate_limit_payload(&json!({
            "rateLimits": {"secondary": {"windowDurationMins": 10080, "usedPercent": 34}},
            "rateLimitResetCredits": credits,
        }))
        .unwrap();
        let entries = [HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::CodexUsage(limits, 1_700_000_000),
        }];
        let lines = harness_limits_detail_lines_at(&entries, false, None, None, now);
        assert_eq!(lines.last().unwrap(), expected, "{credits}");
        assert!(
            !lines
                .iter()
                .any(|line| line.trim_start().starts_with("expires"))
        );
        assert!(!lines.iter().any(|line| line.contains("unknown expiry")));
    }
}

#[test]
fn harness_limits_overlay_renders_above_footer_and_clamps_horizontally() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message:
                "very long error message that should force the overlay to use terminal clamping"
                    .to_owned(),
        },
    }];

    render_to_text(&mut app, 44, 16);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x.saturating_add(hit.area.width.saturating_sub(1)),
        hit.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 44, 16);
    let overlay = app
        .harness_limits_overlay
        .as_ref()
        .expect("harness limits overlay")
        .area
        .expect("overlay area");

    assert!(overlay.y.saturating_add(overlay.height) <= hit.area.y);
    assert!(overlay.x.saturating_add(overlay.width) <= 44);
    assert!(overlay.width <= 44);
    assert!(buffer_to_text(&buffer).contains("Harness Limits"));
    assert!(buffer_to_text(&buffer).contains("Codex"));
    let mut width = |height| {
        render_to_buffer(&mut app, 160, height);
        app.harness_limits_overlay
            .as_ref()
            .unwrap()
            .area
            .unwrap()
            .width
    };
    assert_eq!(width(100), width(40));
    assert!(width(100) < 144);
}

#[test]
fn harness_limits_overlay_scrolls_by_visual_rows_with_keyboard_and_mouse() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, _) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(24)];
    app.harness_limits_warning = Some(
        "provider warning with enough detail to wrap across more than one visual row".repeat(2),
    );
    let logical_row_count = harness_limits_detail_rows(
        &app.harness_limits,
        app.harness_limits_pending,
        app.harness_limits_last_refresh
            .map(|last_refresh| last_refresh.elapsed()),
        app.harness_limits_warning.as_deref(),
    )
    .len();
    open_harness_limits_overlay_for_test(&mut app, 52, 10);

    let overlay = app
        .harness_limits_overlay
        .clone()
        .expect("harness limits overlay");
    assert!(overlay.max_scroll > overlay.viewport_rows);
    let visual_row_count = overlay.max_scroll + overlay.viewport_rows;
    assert!(visual_row_count > logical_row_count);
    let text = render_to_text(&mut app, 52, 10);
    assert!(text.contains(&format!(
        "Harness Limits 1-{}/{visual_row_count}",
        overlay.viewport_rows
    )));

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 1);
    let text = render_to_text(&mut app, 52, 10);
    assert!(text.contains(&format!(
        "Harness Limits 2-{}/{visual_row_count}",
        overlay.viewport_rows + 1
    )));

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().scroll,
        (overlay.viewport_rows + 1).min(overlay.max_scroll)
    );
    app.handle_key(
        KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 1);

    app.handle_key(
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().scroll,
        overlay.max_scroll
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);

    let area = app
        .harness_limits_overlay
        .as_ref()
        .unwrap()
        .area
        .expect("overlay area");
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, area.x, area.y));
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 3);
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, area.x, area.y));
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);
}

#[test]
fn harness_limits_overlay_preserves_and_clamps_scroll_and_reopens_at_top() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (app_tx, _) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(24)];
    open_harness_limits_overlay_for_test(&mut app, 52, 10);
    app.handle_key(
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let prior_scroll = app.harness_limits_overlay.as_ref().unwrap().scroll;
    assert!(prior_scroll > 0);

    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(30)];
    render_to_text(&mut app, 52, 10);
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().scroll,
        prior_scroll
    );

    render_to_text(&mut app, 52, 40);
    let resized_overlay = app.harness_limits_overlay.as_ref().unwrap();
    assert_eq!(resized_overlay.scroll, resized_overlay.max_scroll);
    assert!(resized_overlay.scroll < prior_scroll);

    render_to_text(&mut app, 52, 10);
    app.handle_key(
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(1)];
    render_to_text(&mut app, 52, 10);
    let refreshed_overlay = app.harness_limits_overlay.as_ref().unwrap();
    assert_eq!(refreshed_overlay.max_scroll, 0);
    assert_eq!(refreshed_overlay.scroll, 0);

    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(24)];
    render_to_text(&mut app, 80, 10);
    app.handle_key(
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.as_ref().unwrap().scroll > 0);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0));
    assert!(app.harness_limits_overlay.is_none());

    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);
    render_to_text(&mut app, 52, 10);
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);
}

#[test]
fn harness_limits_overlay_styles_rate_limit_reached_as_error() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(12.0, 34.0, None, None, true),
    }];

    render_to_text(&mut app, 80, 16);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x.saturating_add(hit.area.width.saturating_sub(1)),
        hit.area.y,
    ));

    let buffer = render_to_buffer(&mut app, 80, 16);
    let alert = text_position(&buffer, "Rate Limit Reached").expect("rate limit alert");

    assert_eq!(buffer[alert].fg, app.palette.error);
    assert!(!buffer_to_text(&buffer).contains("rate limit reached: yes"));
    assert!(!buffer_to_text(&buffer).contains("rate limit reached: no"));
}

#[test]
fn harness_limits_footer_click_opens_overlay_from_whole_field() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(12.0, 34.0, None, None, false),
    }];
    render_to_text(&mut app, 120, 12);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x.saturating_add(hit.area.width.saturating_sub(1)),
        hit.area.y,
    ));

    assert_eq!(
        app.harness_limits_overlay
            .as_ref()
            .map(|overlay| overlay.anchor),
        Some(hit.area)
    );
}

#[test]
fn duplicate_harness_limits_footer_fields_open_from_left_and_right_zones() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.footer_config.fields = vec![FooterField::HarnessLimits];
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits_pending = true;
    render_to_text(&mut app, 120, 12);
    let hits = app
        .layout
        .footer_field_hits
        .iter()
        .filter(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .collect::<Vec<_>>();

    assert_eq!(hits.len(), 2);
    for hit in hits {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
        assert_eq!(
            app.harness_limits_overlay
                .as_ref()
                .map(|overlay| overlay.anchor),
            Some(hit.area)
        );
    }
}

#[test]
fn harness_limits_overlay_dismisses_on_outside_click_and_esc() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.harness_limits_pending = true;
    render_to_text(&mut app, 120, 28);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 120, 28);
    let overlay_area = app
        .harness_limits_overlay
        .as_ref()
        .expect("harness limits overlay")
        .area
        .expect("overlay area");
    assert!(!point_in_rect(0, 0, overlay_area));

    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_none());

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_some());
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_none());
}

#[test]
fn non_harness_footer_click_does_not_open_limits_overlay() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.footer_config.fields = vec![FooterField::Workspace, FooterField::HarnessLimits];
    app.footer_config.right_fields.clear();
    app.harness_limits_pending = true;
    render_to_text(&mut app, 120, 12);
    let footer_y = 11;

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 0, footer_y));

    assert!(app.harness_limits_overlay.is_none());
}

#[test]
fn modal_dialogs_suppress_harness_limits_overlay() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        anchor: Rect::new(10, 10, 12, 1),
        area: Some(Rect::new(10, 4, 32, 8)),
        viewport_rows: 6,
        ..Default::default()
    });
    app.confirmation = Some((
        "Abort all active workflow tasks?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    render_to_text(&mut app, 120, 28);

    assert!(app.harness_limits_overlay.is_none());
}

#[test]
fn codex_pending_request_suppresses_harness_limits_overlay() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    app.harness_limits_pending = true;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();
    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Approve command?".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "Approve".to_owned(),
                    description: "allow it".to_owned(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "Deny".to_owned(),
                    description: "reject it".to_owned(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    let text = render_to_text(&mut app, 120, 28);
    assert!(text.contains("Approve command?"));
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_none());

    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        anchor: hit.area,
        area: Some(Rect::new(40, 18, 32, 8)),
        viewport_rows: 6,
        ..Default::default()
    });
    render_to_text(&mut app, 120, 28);
    assert!(app.harness_limits_overlay.is_none());

    app.harness_limits_overlay = Some(HarnessLimitsOverlay {
        anchor: hit.area,
        area: Some(Rect::new(40, 18, 32, 8)),
        viewport_rows: 6,
        ..Default::default()
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.harness_limits_overlay.is_none());
    assert!(answer_receiver.try_recv().is_err());
    assert!(
        matches!(active_tab_kind(&app), Some(MainTabKind::CodexSession(tab)) if tab.pending_question.is_some())
    );
}

#[test]
fn harness_limits_detail_lines_show_marker_only_rate_limit() {
    let entries = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status_with_windows(Vec::new(), true),
    }];

    let text = harness_limits_detail_lines_at(&entries, false, None, None, 0).join("\n");

    assert_eq!(
        text,
        format!("Codex Usage\n  Rate Limit Reached\nReset Credits  {BANKED_RESET_BUTTON}")
    );
    assert_eq!(
        harness_limits_footer(&entries, false).unwrap(),
        ("Codex Rate Limit Reached".to_owned(), FooterTone::Error)
    );
}
