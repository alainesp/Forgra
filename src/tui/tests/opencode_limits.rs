use super::*;
use crate::opencode_limits::{LimitsOutcome, parse_usage};

fn select_opencode(app: &mut TuiApp, model: Option<&str>) {
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::OpenCode;
    app.composer
        .targets
        .entry(InteractiveHarness::OpenCode)
        .or_default()
        .model = model.map(str::to_owned);
}

fn limits_outcome(data: serde_json::Value) -> LimitsOutcome {
    parse_usage(&serde_json::to_vec(&json!({"location": {}, "data": data})).unwrap())
}

fn deliver(app: &mut TuiApp, outcome: Result<LimitsOutcome, String>) {
    let generation = app.opencode_limits.begin_refresh(Instant::now());
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
        generation, outcome,
    )));
}

fn combined_limits() -> LimitsOutcome {
    limits_outcome(json!({
        "workspace": {"id": "wrk_fixture_private", "name": "private@example.com", "usageURL": "https://private.example"},
        "go": {
            "rolling": {"percent": 15, "limited": false, "resetsAt": 1_792_890_000_000_i64},
            "weekly": {"percent": 30, "limited": false, "resetsAt": 1_793_232_000_000_i64},
            "monthly": {"percent": 40, "limited": false, "resetsAt": 1_793_491_200_000_i64}
        },
        "budgets": [{
            "id": "rule_fixture_private",
            "limit": 20,
            "spent": 7.6,
            "scope": "combined",
            "per": "set",
            "coverage": "all",
            "models": [],
            "vendors": [],
            "picked": false,
            "shared": true,
            "resetsAt": 1_793_491_200_000_i64
        }]
    }))
}

fn render_limits_footer(app: &mut TuiApp, width: u16) -> (String, Vec<FooterFieldHit>) {
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    let text = render_to_text(app, width, 16);
    let hits = app.layout.footer_field_hits.clone();
    (text.lines().last().unwrap().to_owned(), hits)
}

#[test]
fn opencode_footer_loading_empty_unavailable_and_failed_states_stay_quiet() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    assert!(app.limit_relevance.opencode);
    let (footer, hits) = render_limits_footer(&mut app, 120);
    assert!(!footer.contains("OpenCode"), "{footer}");
    assert!(hits.iter().all(|hit| hit.view != LimitsView::OpenCode));

    for outcome in [
        Ok(LimitsOutcome::NoLimits),
        Ok(LimitsOutcome::Unsupported),
        Err("OpenCode usage limits request failed.".to_owned()),
    ] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        select_opencode(&mut app, Some("opencode/fixture-model"));
        app.sync_limit_relevance();
        deliver(&mut app, outcome);
        let (footer, hits) = render_limits_footer(&mut app, 120);
        assert!(!footer.contains("OpenCode"), "{footer}");
        assert!(hits.iter().all(|hit| hit.view != LimitsView::OpenCode));
    }

    // The dialog distinguishes loading, no limits reported, unavailable and a
    // failed read without making the unavailable states errors.
    let (_temp, root) = temp_root();
    let mut loading = test_app(root.clone());
    select_opencode(&mut loading, None);
    loading.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let text = render_to_text(&mut loading, 120, 30);
    assert!(text.contains("OpenCode Harness Limits"));
    assert!(text.contains("loading OpenCode limits"), "{text}");
    assert!(!text.contains("Reset Credits"));

    let (_temp, root) = temp_root();
    let mut empty = test_app(root);
    select_opencode(&mut empty, None);
    empty.sync_limit_relevance();
    deliver(&mut empty, Ok(LimitsOutcome::NoLimits));
    empty.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let text = render_to_text(&mut empty, 120, 30);
    assert!(text.contains("no limits reported"), "{text}");
    assert!(!text.contains("limits unavailable"));
    assert!(!text.contains("error:"));
    assert!(!text.contains("Reset Credits"));

    let (_temp, root) = temp_root();
    let mut unsupported = test_app(root);
    select_opencode(&mut unsupported, None);
    unsupported.sync_limit_relevance();
    deliver(&mut unsupported, Ok(LimitsOutcome::Unsupported));
    unsupported.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let text = render_to_text(&mut unsupported, 120, 30);
    assert!(text.contains("limits unavailable"), "{text}");
    assert!(!text.contains("error:"));
    assert!(!text.contains("Reset Credits"));

    let (_temp, root) = temp_root();
    let mut failed = test_app(root);
    select_opencode(&mut failed, None);
    failed.sync_limit_relevance();
    deliver(
        &mut failed,
        Err("OpenCode usage limits request failed.".to_owned()),
    );
    failed.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let text = render_to_text(&mut failed, 120, 30);
    assert!(text.contains("limits unavailable"), "{text}");
    assert!(text.contains("error: OpenCode usage limits request failed."));
    assert!(!text.contains("Reset Credits"));
}

#[test]
fn opencode_footer_click_dialog_palette_overview_and_no_reset_controls() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.opencode_limits.on_open(0);
    app.sync_limit_relevance();
    deliver(&mut app, Ok(combined_limits()));
    let (footer, hits) = render_limits_footer(&mut app, 160);
    assert!(
        footer.contains("OpenCode Go 5h 85% wk 70% mo 60% · budget $12.40 left"),
        "{footer}"
    );
    assert!(
        !footer.contains("wrk_fixture_private") && !footer.contains("private@example.com"),
        "{footer}"
    );
    let hit = hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits && hit.view == LimitsView::OpenCode)
        .copied()
        .expect("OpenCode footer hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x + hit.area.width / 2,
            hit.area.y,
        ),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().view,
        LimitsView::OpenCode
    );
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("OpenCode Harness Limits"));
    assert!(text.contains("$12.40 left of $20.00"), "{text}");
    assert!(text.contains("All spend"));
    assert!(text.contains("resets "), "{text}");
    assert!(!text.contains("Reset Credits"));
    assert!(!text.contains("Use banked reset"));
    assert!(!text.contains("wrk_fixture_private"));
    assert!(!text.contains("private@example.com"));
    assert!(app.layout.banked_reset_hits.is_empty());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(!app.confirming_banked_reset());
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();

    // The palette opens the dedicated view even when the footer is hidden.
    app.harness_limits_overlay = None;
    app.footer_config.fields.clear();
    app.footer_config.right_fields.clear();
    app.command_palette = Some(CommandPalette {
        query: "opencode harness limits".into(),
        selected: 0,
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().view,
        LimitsView::OpenCode
    );
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("Go") && text.contains("85% left"), "{text}");
    assert!(text.contains("$12.40 left of $20.00"), "{text}");
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();

    // The overview includes the OpenCode section and still shows Codex-only reset
    // controls for Codex, but the OpenCode view has none.
    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(1)];
    app.command_palette = Some(CommandPalette {
        query: "harness limits".into(),
        selected: 0,
    });
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let text = render_to_text(&mut app, 160, 40);
    assert!(text.contains("Codex Usage"), "{text}");
    assert!(text.contains("Reset Credits"), "{text}");
    assert!(text.contains("OpenCode"), "{text}");
    assert!(text.contains("Go"), "{text}");
    assert!(text.contains("Console budgets"), "{text}");
}

#[test]
fn opencode_only_overview_omits_codex_reset_controls() {
    let (_temp, root) = temp_root();
    let roles = crate::harness_config::HARNESS_ROLE_INFOS
        .iter()
        .map(|info| format!(r#""{}":"oc""#, info.id))
        .collect::<Vec<_>>()
        .join(",");
    write_forgra_config(
        &root,
        &format!(
            r#"{{
                "harness_profiles": {{"oc": {{"harness":"opencode","model":"opencode/fixture-model"}}}},
                "roles": {{{roles}}}
            }}"#
        ),
    );
    let mut app = test_app(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    assert!(app.limit_relevance.opencode);
    assert!(!app.limit_relevance.codex);
    deliver(&mut app, Ok(combined_limits()));
    let (footer, hits) = render_limits_footer(&mut app, 160);
    assert!(footer.contains("OpenCode Go 5h 85%"), "{footer}");
    assert!(!footer.contains("Codex"));
    assert!(hits.iter().all(|hit| hit.view != LimitsView::Codex));
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    let text = render_to_text(&mut app, 160, 40);
    assert!(text.contains("OpenCode"), "{text}");
    assert!(!text.contains("Codex Usage"), "{text}");
    assert!(!text.contains("Reset Credits"), "{text}");
    assert!(!text.contains("Use banked reset"), "{text}");
    assert!(app.layout.banked_reset_hits.is_empty());
}

#[test]
fn opencode_footer_collapses_without_truncating_numbers_or_units() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    deliver(&mut app, Ok(combined_limits()));
    for width in [30, 36, 48, 64, 80, 120] {
        let (footer, hits) = render_limits_footer(&mut app, width);
        assert!(footer.contains("OpenCode"), "{width}: {footer}");
        if width < 58 {
            assert!(footer.contains('+'), "{width}: {footer}");
        }
        assert!(!footer.ends_with("% "), "{width}: {footer}");
        assert!(!footer.ends_with('$'), "{width}: {footer}");
        assert!(!footer.ends_with("budget"), "{width}: {footer}");
        assert!(
            hits.iter()
                .any(|hit| hit.view == LimitsView::OpenCode
                    && hit.field == FooterField::HarnessLimits),
            "{width}: {footer}"
        );
    }
}

#[test]
fn opencode_footer_coexists_with_codex_and_antigravity_and_stays_whole() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_opencode(&mut app, Some("opencode/fixture-model"));
    for (harness, model) in [
        (InteractiveHarness::Codex, "gpt"),
        (InteractiveHarness::Antigravity, "Gemini"),
    ] {
        let mut chat = InteractiveSessionRecord::new(
            harness,
            "Chat".into(),
            root.clone(),
            None,
            vec![],
            vec![],
            1,
        );
        chat.push_running_turn(Some(model.into()), None);
        app.interactive_sessions.push(chat);
    }
    app.harness_limits = vec![harness_limit_entry_with_reset_credit_expiries(1)];
    app.agy_limits.finish(
        Ok(crate::antigravity_limits::parse_usage(include_bytes!(
            "../../../tests/fixtures/agy_usage.json"
        ))
        .unwrap()),
        OffsetDateTime::now_utc().unix_timestamp(),
    );
    app.sync_limit_relevance();
    deliver(&mut app, Ok(combined_limits()));
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    for width in [50, 72, 100, 160] {
        let text = render_to_text(&mut app, width, 16);
        let footer = text.lines().last().unwrap();
        assert!(footer.contains("OpenCode"), "{width}: {footer}");
        assert!(footer.contains("Codex"), "{width}: {footer}");
        assert!(footer.contains("Agy"), "{width}: {footer}");
        for value in ["budget $", "left", "%"] {
            if footer.contains(value) {
                assert!(!footer.ends_with("budget $"), "{width}: {footer}");
            }
        }
        assert!(
            app.layout
                .footer_field_hits
                .iter()
                .any(|hit| hit.view == LimitsView::OpenCode),
            "{width}: {footer}"
        );
        assert!(
            app.layout
                .footer_field_hits
                .iter()
                .any(|hit| hit.view == LimitsView::Codex),
            "{width}: {footer}"
        );
        assert!(
            app.layout
                .footer_field_hits
                .iter()
                .any(|hit| hit.view == LimitsView::Antigravity),
            "{width}: {footer}"
        );
    }
}

#[test]
fn opencode_budget_selection_follows_active_model_changes_and_staleness() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_opencode(&mut app, Some("acme/a"));
    app.sync_limit_relevance();
    deliver(
        &mut app,
        Ok(limits_outcome(json!({
            "budgets": [{
                "id": "model-a",
                "limit": 10,
                "spent": 9,
                "coverage": "models",
                "models": [{"providerID": "acme", "modelID": "a", "name": "A"}],
                "vendors": [],
                "resetsAt": 1_793_491_200_000_i64
            }, {
                "id": "vendor-openai",
                "limit": 100,
                "spent": 80,
                "coverage": "models",
                "models": [],
                "vendors": ["OpenAI"],
                "resetsAt": 1_793_491_200_000_i64
            }, {
                "id": "all",
                "limit": 50,
                "spent": 20,
                "coverage": "all",
                "models": [],
                "vendors": [],
                "resetsAt": 1_793_491_200_000_i64
            }]
        }))),
    );
    let (footer, _) = render_limits_footer(&mut app, 160);
    assert!(footer.contains("OpenCode budget $1.00 left"), "{footer}");
    select_opencode(&mut app, Some("openai/gpt-6"));
    let (footer, _) = render_limits_footer(&mut app, 160);
    assert!(footer.contains("OpenCode budget $20.00 left"), "{footer}");
    select_opencode(&mut app, Some("other/model"));
    let (footer, _) = render_limits_footer(&mut app, 160);
    assert!(footer.contains("OpenCode budget $30.00 left"), "{footer}");

    // A failed refresh keeps the last snapshot and its tones, marked stale in
    // both places.
    let stale_tones_before = app
        .opencode_limits
        .footer_line(&app.limit_relevance.opencode_models, 0, app.palette, 200)
        .unwrap()
        .into_iter()
        .map(|span| span.style)
        .collect::<Vec<_>>();
    deliver(
        &mut app,
        Err("OpenCode usage limits request failed.".to_owned()),
    );
    let (stale_footer, _) = render_limits_footer(&mut app, 160);
    assert!(
        stale_footer.contains("OpenCode budget $30.00 left stale"),
        "{stale_footer}"
    );
    let stale_tones_after = app
        .opencode_limits
        .footer_line(&app.limit_relevance.opencode_models, 0, app.palette, 200)
        .unwrap()
        .into_iter()
        .map(|span| span.style)
        .collect::<Vec<_>>();
    assert_eq!(
        stale_tones_after[..stale_tones_before.len()],
        stale_tones_before[..]
    );
    app.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("warning: OpenCode usage limits request failed."));
    assert!(text.contains("Stale limits"));
    assert!(text.contains("$30.00 left of $50.00"));
}

#[tokio::test]
async fn opencode_service_uses_fake_fixture_read_only_and_schedules_cadence_and_activity() {
    let Some(record) = crate::test_support::fake_harness_record(
        "tui::tests::opencode_limits::opencode_service_uses_fake_fixture_read_only_and_schedules_cadence_and_activity",
        "opencode",
        "opencode-limits",
    ) else {
        return;
    };
    let (_temp, root) = crate::test_support::temp_git_repo();
    std::fs::write(
        record.with_extension("opencode-limits-scenario"),
        "combined",
    )
    .unwrap();
    let mut owner = test_app(root.clone());
    select_opencode(&mut owner, Some("opencode/fixture-model"));
    let mut passive = test_app(root.clone());
    select_opencode(&mut passive, Some("opencode/fixture-model"));
    assert!(!passive.owns_workspace());
    passive.sync_limit_relevance();
    assert!(passive.limit_relevance.opencode);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let shutdown = CancellationToken::new();
    assert!(passive.service_opencode_limits(&tx, Instant::now(), &shutdown));
    assert!(!passive.service_opencode_limits(&tx, Instant::now(), &shutdown));
    let TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(generation, result)) =
        rx.recv().await.unwrap()
    else {
        panic!("expected OpenCode limits refresh");
    };
    passive.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
        generation, result,
    )));
    passive.sync_limit_relevance();
    let (footer, _) = render_limits_footer(&mut passive, 160);
    assert!(
        footer.contains("OpenCode Go 5h 85% wk 70% mo 60%"),
        "{footer}"
    );
    assert!(!footer.contains("private@example.com"));
    let calls = std::fs::read_to_string(&record).unwrap();
    let call: serde_json::Value = serde_json::from_str(calls.lines().next().unwrap()).unwrap();
    let args = call["args"].as_array().unwrap();
    let args: Vec<_> = args.iter().map(|value| value.as_str().unwrap()).collect();
    assert_eq!(&args[..3], ["api", "get", "/api/experimental/usage/limits"]);
    assert_eq!(
        std::fs::canonicalize(call["cwd"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&root).unwrap()
    );
    let env: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(record.with_extension("opencode-limits-env")).unwrap(),
    )
    .unwrap();
    assert_eq!(env["OPENCODE_DISABLE_AUTOUPDATE"], json!("true"));
    assert_eq!(env["OPENCODE_DISABLE_PROJECT_CONFIG"], json!("true"));

    // Scheduled five-minute refresh does not run early.
    let after_fetch = Instant::now();
    assert!(!passive.service_opencode_limits(
        &tx,
        after_fetch + Duration::from_secs(299),
        &shutdown
    ));
    assert!(passive.service_opencode_limits(
        &tx,
        after_fetch + HARNESS_LIMITS_REFRESH_INTERVAL,
        &shutdown
    ));
    let TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(generation, result)) =
        rx.recv().await.unwrap()
    else {
        panic!("expected cadence refresh");
    };
    passive.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
        generation, result,
    )));

    // Post-turn/step activity is coalesced and limited to one refresh per minute.
    let activity_start = Instant::now();
    passive.note_opencode_activity();
    passive.note_opencode_activity();
    assert!(passive.service_opencode_limits(
        &tx,
        activity_start + Duration::from_secs(1),
        &shutdown
    ));
    let TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(generation, result)) =
        rx.recv().await.unwrap()
    else {
        panic!("expected activity refresh");
    };
    passive.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
        generation, result,
    )));
    passive.note_opencode_activity();
    assert!(!passive.service_opencode_limits(
        &tx,
        activity_start + Duration::from_secs(30),
        &shutdown
    ));
    assert!(passive.service_opencode_limits(
        &tx,
        activity_start + Duration::from_secs(62),
        &shutdown
    ));
    let TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(generation, result)) =
        rx.recv().await.unwrap()
    else {
        panic!("expected coalesced activity refresh");
    };
    passive.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
        generation, result,
    )));

    // Dialog opening retries a failed read and discards stale values on
    // invalidation instead of showing them stale.
    passive.invalidate_opencode_limits();
    assert!(!passive.opencode_limits.has_snapshot());
    passive.sync_limit_relevance();
    assert!(passive.service_opencode_limits(
        &tx,
        activity_start + Duration::from_secs(63),
        &shutdown
    ));
    let TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(generation, result)) =
        rx.recv().await.unwrap()
    else {
        panic!("expected invalidated refresh");
    };
    passive.invalidate_opencode_limits();
    passive.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
        generation, result,
    )));
    assert!(!passive.opencode_limits.has_snapshot());
    assert!(!passive.opencode_limits.pending());
    assert!(passive.service_opencode_limits(
        &tx,
        activity_start + Duration::from_secs(64),
        &shutdown
    ));
    let TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(generation, result)) =
        rx.recv().await.unwrap()
    else {
        panic!("expected replacement refresh");
    };
    passive.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::OpenCodeLimits(
        generation, result,
    )));
    assert!(passive.opencode_limits.has_snapshot());
    assert!(
        owner.limit_relevance.opencode || {
            owner.sync_limit_relevance();
            owner.limit_relevance.opencode
        }
    );
    shutdown.cancel();
}

#[test]
fn opencode_activity_hooks_fire_from_task_step_and_chat_terminal_events() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    let (task_key, _) = seed_active_task_tab(&mut app, "task");
    app.handle_task_event(
        task_key,
        TaskEvent::StepFinished {
            task_id: uuid::Uuid::new_v4(),
            step_id: "implement".into(),
            harness: Some(HarnessKind::OpenCode),
        },
    );
    let mut tab = codex_session_stub("OpenCode chat");
    tab.harness = InteractiveHarness::OpenCode;
    tab.active_turn_generation = Some(1);
    tab.turn_generation = 1;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.handle_codex_session_event(tab_id, CodexSessionEvent::Stopped);
    // Both hooks only mark the background request; nothing blocks the event loop.
    assert!(!app.opencode_limits.pending());
}

#[test]
fn opencode_footer_and_dialog_render_and_type_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    deliver(&mut app, Ok(combined_limits()));
    let _guard = crate::tui::guarded_fs::forbid_io();
    let (footer, _) = render_limits_footer(&mut app, 160);
    assert!(footer.contains("OpenCode Go 5h 85%"), "{footer}");
    app.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("OpenCode Go"), "{text}");
    assert!(text.contains("Console budgets"), "{text}");
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("OpenCode"), "{text}");
}
