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
            "rolling": {"percent": 15, "limited": false, "resetsAt": 4_102_444_800_000_i64},
            "weekly": {"percent": 30, "limited": false, "resetsAt": 4_102_444_800_000_i64},
            "monthly": {"percent": 40, "limited": false, "resetsAt": 4_102_444_800_000_i64}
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

fn aligned_limits() -> LimitsOutcome {
    limits_outcome(json!({
        "go": {
            "rolling": {"percent": 15, "limited": false, "resetsAt": 4_102_444_800_000_i64},
            "weekly": {"percent": 30, "limited": true},
            "monthly": {"percent": 0, "limited": false, "resetsAt": 4_102_444_800_000_i64}
        },
        "budgets": [{
            "id": "all",
            "limit": 20,
            "spent": 7.6,
            "coverage": "all",
            "models": [],
            "vendors": []
        }, {
            "id": "models",
            "limit": 5,
            "spent": 1.5,
            "coverage": "models",
            "models": [],
            "vendors": ["alpha", "beta"],
            "resetsAt": 1_793_491_200_000_i64
        }, {
            "id": "zero",
            "limit": 0,
            "spent": 0,
            "coverage": "all",
            "models": [],
            "vendors": []
        }]
    }))
}

fn long_coverage_limits() -> LimitsOutcome {
    limits_outcome(json!({
        "budgets": [{
            "id": "long",
            "limit": 20,
            "spent": 20,
            "coverage": "models",
            "models": [],
            "vendors": [
                "alpha",
                "beta",
                "gamma",
                "delta",
                "epsilon",
                "zeta-id-01",
                "eta-id-02"
            ]
        }]
    }))
}

fn limits_overlay_rows(app: &mut TuiApp, buffer: &Buffer) -> (Rect, Vec<String>) {
    let popup = app
        .harness_limits_overlay
        .as_ref()
        .and_then(|overlay| overlay.area)
        .expect("limits overlay area");
    let rows = (popup.y + 1..popup.y + popup.height.saturating_sub(1))
        .map(|y| buffer_row_text(buffer, y, popup.x + 1, popup.width.saturating_sub(2)))
        .collect();
    (popup, rows)
}

fn assert_no_dedicated_opencode_heading(rows: &[String]) {
    assert!(
        rows.iter()
            .all(|row| !row.trim_start().starts_with("OpenCode")),
        "dedicated OpenCode dialog should not repeat its heading: {rows:?}"
    );
}

fn limits_row(rows: &[String], needle: &str) -> String {
    rows.iter()
        .find(|row| row.contains(needle))
        .unwrap_or_else(|| panic!("missing row containing {needle:?}: {rows:?}"))
        .clone()
}

fn row_fragment_column(row: &str, fragment: &str) -> usize {
    let offset = row
        .find(fragment)
        .unwrap_or_else(|| panic!("missing fragment {fragment:?} in {row:?}"));
    UnicodeWidthStr::width(&row[..offset])
}

fn assert_limits_row_fragment_error_style(
    app: &TuiApp,
    buffer: &Buffer,
    popup: Rect,
    rows: &[String],
    needle: &str,
    fragment: &str,
) {
    let (row_index, row) = rows
        .iter()
        .enumerate()
        .find(|(_, row)| row.contains(needle))
        .unwrap_or_else(|| panic!("missing row containing {needle:?}: {rows:?}"));
    let x = popup.x + 1 + row_fragment_column(row, fragment) as u16;
    let y = popup.y + 1 + row_index as u16;
    let cell = &buffer[(x, y)];
    let expected = app.palette.footer_style(FooterTone::Error);
    assert_eq!(Some(cell.fg), expected.fg, "{fragment} in {needle}");
    assert_eq!(
        cell.modifier, expected.add_modifier,
        "{fragment} in {needle}"
    );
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
    let buffer = render_to_buffer(&mut loading, 120, 30);
    let text = buffer_to_text(&buffer);
    let (_, rows) = limits_overlay_rows(&mut loading, &buffer);
    assert!(text.contains("OpenCode Harness Limits"));
    assert!(text.contains("loading OpenCode limits"), "{text}");
    assert!(!text.contains("Reset Credits"));
    assert_no_dedicated_opencode_heading(&rows);
    assert_eq!(rows[0].trim(), "loading OpenCode limits", "{rows:?}");

    let (_temp, root) = temp_root();
    let mut empty = test_app(root);
    select_opencode(&mut empty, None);
    empty.sync_limit_relevance();
    deliver(&mut empty, Ok(LimitsOutcome::NoLimits));
    empty.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let buffer = render_to_buffer(&mut empty, 120, 30);
    let text = buffer_to_text(&buffer);
    let (_, rows) = limits_overlay_rows(&mut empty, &buffer);
    assert!(text.contains("no limits reported"), "{text}");
    assert!(!text.contains("limits unavailable"));
    assert!(!text.contains("error:"));
    assert!(!text.contains("Reset Credits"));
    assert_no_dedicated_opencode_heading(&rows);
    assert!(rows[0].starts_with("Refreshed:"), "{rows:?}");
    assert_eq!(rows[1].trim(), "no limits reported", "{rows:?}");

    let (_temp, root) = temp_root();
    let mut unsupported = test_app(root);
    select_opencode(&mut unsupported, None);
    unsupported.sync_limit_relevance();
    deliver(&mut unsupported, Ok(LimitsOutcome::Unsupported));
    unsupported.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let buffer = render_to_buffer(&mut unsupported, 120, 30);
    let text = buffer_to_text(&buffer);
    let (_, rows) = limits_overlay_rows(&mut unsupported, &buffer);
    assert!(text.contains("limits unavailable"), "{text}");
    assert!(!text.contains("error:"));
    assert!(!text.contains("Reset Credits"));
    assert_no_dedicated_opencode_heading(&rows);
    assert_eq!(rows[0].trim(), "limits unavailable", "{rows:?}");

    let (_temp, root) = temp_root();
    let mut failed = test_app(root);
    select_opencode(&mut failed, None);
    failed.sync_limit_relevance();
    deliver(
        &mut failed,
        Err("OpenCode usage limits request failed.".to_owned()),
    );
    failed.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let buffer = render_to_buffer(&mut failed, 120, 30);
    let text = buffer_to_text(&buffer);
    let (_, rows) = limits_overlay_rows(&mut failed, &buffer);
    assert!(text.contains("limits unavailable"), "{text}");
    assert!(text.contains("error: OpenCode usage limits request failed."));
    assert!(!text.contains("Reset Credits"));
    assert_no_dedicated_opencode_heading(&rows);
    assert_eq!(rows[0].trim(), "limits unavailable", "{rows:?}");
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
    let buffer = render_to_buffer(&mut app, 160, 36);
    let text = buffer_to_text(&buffer);
    let (_, rows) = limits_overlay_rows(&mut app, &buffer);
    assert!(text.contains("OpenCode Harness Limits"));
    assert!(text.contains("$12.40 left of $20.00"), "{text}");
    assert!(text.contains("All spend"));
    assert!(text.contains("resets "), "{text}");
    assert!(!text.contains("Reset Credits"));
    assert!(!text.contains("Use banked reset"));
    assert!(!text.contains("wrk_fixture_private"));
    assert!(!text.contains("private@example.com"));
    assert_no_dedicated_opencode_heading(&rows);
    assert!(rows[0].starts_with("Refreshed:"), "{rows:?}");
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

    // The former palette name opens the overview even when the footer is hidden.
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
        LimitsView::Overview
    );
    let text = render_to_text(&mut app, 160, 36);
    assert!(
        text.contains("Codex Usage") && text.contains("Antigravity"),
        "{text}"
    );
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

fn opencode_only_app(root: Utf8PathBuf) -> TuiApp {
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
    app
}

#[test]
fn opencode_only_overview_includes_all_providers_without_changing_footer() {
    let (_temp, root) = temp_root();
    let mut app = opencode_only_app(root);
    deliver(&mut app, Ok(combined_limits()));
    let (footer, hits) = render_limits_footer(&mut app, 160);
    assert!(footer.contains("OpenCode Go 5h 85%"), "{footer}");
    assert!(!footer.contains("Codex"));
    assert!(hits.iter().all(|hit| hit.view != LimitsView::Codex));
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    let text = render_to_text(&mut app, 160, 40);
    assert!(text.contains("OpenCode"), "{text}");
    assert!(text.contains("Codex Usage"), "{text}");
    assert!(text.contains("Antigravity"), "{text}");
    assert!(text.contains("Use banked reset"), "{text}");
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
fn harness_limits_colors_and_hit_targets_across_providers_and_layouts() {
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
    app.harness_limits = vec![codex_available_limit_entry(70.0, 90.0, None, None)];
    app.agy_limits.finish(
        Ok(serde_json::from_value(json!({"quota": {
            "gemini-5h": {"remaining_fraction": 0.29},
            "gemini-weekly": {"remaining_fraction": 0.09}
        }}))
        .unwrap()),
        100,
    );
    app.sync_limit_relevance();
    deliver(
        &mut app,
        Ok(limits_outcome(json!({"go": {
            "rolling": {"percent": 72, "limited": false},
            "weekly": {"percent": 92, "limited": false}
        }}))),
    );
    let _guard = crate::tui::guarded_fs::forbid_io();
    for right in [false, true] {
        app.footer_config.fields.clear();
        app.footer_config.right_fields.clear();
        if right {
            app.footer_config
                .right_fields
                .push(FooterField::HarnessLimits);
        } else {
            app.footer_config.fields.push(FooterField::HarnessLimits);
        }
        let buffer = render_to_buffer(&mut app, 160, 16);
        for (label, warning, error) in [
            ("Codex", "30%", "10%"),
            ("Agy", "29%", "9%"),
            ("OpenCode Go", "28%", "8%"),
        ] {
            let line = format!("{label} 5h {warning} wk {error}");
            for (value, color) in [(warning, app.palette.warning), (error, app.palette.error)] {
                let (before, y) = buffer_fragment_position(&buffer, &line, &format!(" {value}"));
                let x = before + 1;
                for dx in 0..value.len() as u16 {
                    assert_eq!(buffer[(x + dx, y)].fg, color);
                }
                assert_eq!(buffer[(x - 1, y)].fg, app.palette.muted);
            }
        }
    }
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
    for view in [
        LimitsView::Codex,
        LimitsView::Antigravity,
        LimitsView::OpenCode,
        LimitsView::Overview,
    ] {
        app.open_limits_view(Rect::default(), view);
        let buffer = render_to_buffer(&mut app, 160, 42);
        let (area, rows) = limits_overlay_rows(&mut app, &buffer);
        for (provider, warning, error) in [
            (LimitsView::Codex, "30%", "10%"),
            (LimitsView::Antigravity, "29%", "9%"),
            (LimitsView::OpenCode, "28%", "8%"),
        ] {
            if view != LimitsView::Overview && view != provider {
                continue;
            }
            for (value, color) in [(warning, app.palette.warning), (error, app.palette.error)] {
                let (index, row) = rows
                    .iter()
                    .enumerate()
                    .find(|(_, row)| row.contains(&format!(" {value} ")))
                    .unwrap();
                let x = area.x + 1 + row_fragment_column(row, value) as u16;
                let y = area.y + 1 + index as u16;
                for dx in 0..value.len() as u16 {
                    assert_eq!(buffer[(x + dx, y)].fg, color, "{row}");
                }
                assert_eq!(buffer[(x - 1, y)].fg, app.palette.text);
                assert_eq!(buffer[(x + value.len() as u16, y)].fg, app.palette.text);
            }
        }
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
    let footer = passive
        .opencode_limits
        .footer_entries(&[], 1_792_889_900)
        .join("");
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
fn opencode_dialog_renders_aligned_rows_and_error_styled_trailing_statuses() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    deliver(&mut app, Ok(aligned_limits()));
    app.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let buffer = render_to_buffer(&mut app, 160, 40);
    let (popup, rows) = limits_overlay_rows(&mut app, &buffer);

    let go_5h = limits_row(&rows, "5h");
    let go_weekly = limits_row(&rows, "weekly");
    let go_monthly = limits_row(&rows, "monthly");
    assert!(go_5h.contains("85% left"), "{go_5h}");
    assert!(go_weekly.contains("0% left"), "{go_weekly}");
    assert!(go_monthly.contains("100% left"), "{go_monthly}");
    assert!(!go_5h.contains("limited"), "{go_5h}");
    assert!(go_weekly.trim_end().ends_with("limited"), "{go_weekly}");
    assert!(!go_monthly.contains("limited"), "{go_monthly}");
    let go_reset_columns =
        [&go_5h, &go_weekly, &go_monthly].map(|row| row_fragment_column(row, "reset"));
    assert_eq!(
        go_reset_columns[0], go_reset_columns[1],
        "{go_5h:?} {go_weekly:?}"
    );
    assert_eq!(
        go_reset_columns[0], go_reset_columns[2],
        "{go_5h:?} {go_monthly:?}"
    );

    let all_budget = limits_row(&rows, "$12.40 left of $20.00");
    let models_budget = limits_row(&rows, "$3.50 left of $5.00");
    let zero_budget = limits_row(&rows, "$0.00 left of $0.00");
    assert!(models_budget.contains("alpha, beta"), "{models_budget}");
    assert!(!all_budget.contains("reached"), "{all_budget}");
    assert!(!models_budget.contains("reached"), "{models_budget}");
    assert!(zero_budget.trim_end().ends_with("reached"), "{zero_budget}");
    let coverage_columns = [&all_budget, &models_budget, &zero_budget].map(|row| {
        let fragment = if row.contains("All spend") {
            "All spend"
        } else {
            "alpha, beta"
        };
        row_fragment_column(row, fragment)
    });
    assert_eq!(coverage_columns[0], coverage_columns[1]);
    assert_eq!(coverage_columns[0], coverage_columns[2]);
    let budget_reset_columns =
        [&all_budget, &models_budget, &zero_budget].map(|row| row_fragment_column(row, "reset"));
    assert_eq!(budget_reset_columns[0], budget_reset_columns[1]);
    assert_eq!(budget_reset_columns[0], budget_reset_columns[2]);

    assert_limits_row_fragment_error_style(&app, &buffer, popup, &rows, "weekly", "limited");
    assert_limits_row_fragment_error_style(
        &app,
        &buffer,
        popup,
        &rows,
        "$0.00 left of $0.00",
        "reached",
    );
}

#[test]
fn opencode_overview_section_uses_the_same_aligned_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    deliver(&mut app, Ok(aligned_limits()));
    app.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let dedicated_buffer = render_to_buffer(&mut app, 160, 40);
    let (_, dedicated_rows) = limits_overlay_rows(&mut app, &dedicated_buffer);
    assert_no_dedicated_opencode_heading(&dedicated_rows);
    assert!(
        dedicated_rows[0].starts_with("Refreshed:"),
        "{dedicated_rows:?}"
    );
    let needles = [
        "5h",
        "weekly",
        "monthly",
        "$12.40 left of $20.00",
        "$3.50 left of $5.00",
        "$0.00 left of $0.00",
    ];
    let expected: Vec<_> = needles
        .iter()
        .map(|needle| limits_row(&dedicated_rows, needle).trim_end().to_owned())
        .collect();

    app.open_limits_view(Rect::default(), LimitsView::Overview);
    let overview_buffer = render_to_buffer(&mut app, 160, 50);
    let (overview_popup, overview_rows) = limits_overlay_rows(&mut app, &overview_buffer);
    let overview_start = overview_rows
        .iter()
        .position(|row| row.trim_end() == "OpenCode")
        .expect("overview OpenCode heading");
    let overview_section = &overview_rows[overview_start..];
    assert_eq!(overview_section[0].trim_end(), "OpenCode");
    assert!(
        overview_section.iter().any(|row| row.trim_end() == "Go"),
        "{overview_section:?}"
    );
    assert!(
        overview_section
            .iter()
            .any(|row| row.trim_end() == "Console budgets"),
        "{overview_section:?}"
    );
    let actual: Vec<_> = needles
        .iter()
        .map(|needle| limits_row(overview_section, needle).trim_end().to_owned())
        .collect();
    assert_eq!(actual, expected);
    let go_reset_columns: Vec<_> = actual[..3]
        .iter()
        .map(|row| row_fragment_column(row, "reset"))
        .collect();
    assert!(go_reset_columns.windows(2).all(|pair| pair[0] == pair[1]));
    let budget_reset_columns: Vec<_> = actual[3..]
        .iter()
        .map(|row| row_fragment_column(row, "reset"))
        .collect();
    assert!(
        budget_reset_columns
            .windows(2)
            .all(|pair| pair[0] == pair[1])
    );
    assert_limits_row_fragment_error_style(
        &app,
        &overview_buffer,
        overview_popup,
        &overview_rows,
        "$0.00 left of $0.00",
        "reached",
    );
}

#[test]
fn opencode_narrow_dialog_wraps_long_coverage_without_truncation() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    deliver(&mut app, Ok(long_coverage_limits()));
    app.open_limits_view(Rect::default(), LimitsView::OpenCode);
    let text = render_to_text(&mut app, 40, 30);
    for fragment in [
        "$0.00 left of $20.00",
        "alpha,",
        "beta,",
        "gamma,",
        "delta,",
        "epsilon,",
        "zeta-id-01",
        "eta-id-02",
        "reset unavailable",
        "reached",
    ] {
        assert!(text.contains(fragment), "missing {fragment:?} in:\n{text}");
    }
    assert!(!text.contains('…'), "{text}");
}

#[test]
fn opencode_footer_and_dialog_render_and_type_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    select_opencode(&mut app, Some("opencode/fixture-model"));
    app.sync_limit_relevance();
    deliver(&mut app, Ok(combined_limits()));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let (footer, _) = render_limits_footer(&mut app, 160);
        assert!(footer.contains("OpenCode Go 5h 85%"), "{footer}");
        app.open_limits_view(Rect::default(), LimitsView::OpenCode);
        let text = render_to_text(&mut app, 160, 36);
        assert!(text.contains("OpenCode Harness Limits"), "{text}");
        assert!(text.contains("Go") && text.contains("85% left"), "{text}");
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
}

#[test]
fn harness_limits_aliases_open_overview_without_io() {
    let (_temp, root) = temp_root();
    let mut app = opencode_only_app(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields.clear();
    let (tx, _) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    let _guard = crate::tui::guarded_fs::forbid_io();
    for query in [
        "harness limits",
        "codex",
        "antigravity",
        "opencode",
        "codex harness limits",
        "antigravity harness limits",
        "opencode harness limits",
    ] {
        app.command_palette = Some(CommandPalette {
            query: String::new(),
            selected: 0,
        });
        for ch in query.chars() {
            key(&mut app, KeyCode::Char(ch));
        }
        let palette = app.command_palette.as_ref().unwrap();
        assert_eq!(palette.query, query);
        let entries = app.palette_entries(query);
        let mut matches = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.label.contains("Harness Limits"));
        let (index, entry) = matches.next().unwrap();
        assert_eq!(entry.label, "Harness Limits");
        assert!(matches.next().is_none());
        app.command_palette.as_mut().unwrap().selected = index;
        key(&mut app, KeyCode::Enter);
        let overlay = app.harness_limits_overlay.as_ref().unwrap();
        assert_eq!(overlay.view, LimitsView::Overview);
        assert_eq!(overlay.scroll, 0);
        let text = render_to_text(&mut app, 40, 8);
        assert!(text.contains("Codex Usage"), "{text}");
        assert!(app.layout.footer_field_hits.is_empty());
        key(&mut app, KeyCode::End);
        assert!(app.harness_limits_overlay.as_ref().unwrap().scroll > 0);
        key(&mut app, KeyCode::Esc);
    }
}

#[test]
fn harness_limits_overview_renders_independent_results_without_io() {
    let (_temp, root) = temp_root();
    let mut app = opencode_only_app(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields.clear();
    let render = |app: &mut TuiApp| {
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.open_limits_view(Rect::default(), LimitsView::Overview);
        let buffer = render_to_buffer(app, 130, 42);
        let (_, rows) = limits_overlay_rows(app, &buffer);
        let headings: Vec<_> = rows
            .iter()
            .map(|row| row.trim())
            .filter(|row| matches!(*row, "Codex Usage" | "Antigravity" | "OpenCode"))
            .collect();
        assert_eq!(headings, ["Codex Usage", "Antigravity", "OpenCode"]);
        rows.join("\n")
    };
    let cold = render(&mut app);
    assert_eq!(cold.matches("refreshing").count(), 2);
    assert!(cold.contains("loading OpenCode limits"));
    for failed in [None, Some("Codex"), Some("Antigravity"), Some("OpenCode")] {
        let entry = if failed == Some("Codex") {
            HarnessLimitEntry {
                harness: HarnessKind::Codex,
                status: HarnessLimitStatus::Error {
                    message: "codex offline".into(),
                },
            }
        } else {
            codex_available_limit_entry(17.0, 21.0, None, None)
        };
        publish_usage_limits(&mut app, vec![entry]);
        let agy = if failed == Some("Antigravity") {
            Err("agy offline".into())
        } else {
            Ok(serde_json::from_value(json!({
                "quota": {"gemini-weekly": {"remaining_fraction": 0.64}}
            }))
            .unwrap())
        };
        app.agy_limits
            .finish(agy, OffsetDateTime::now_utc().unix_timestamp());
        if failed == Some("OpenCode") {
            deliver(&mut app, Err("opencode offline".into()));
        } else {
            deliver(&mut app, Ok(combined_limits()));
        }
        let text = render(&mut app);
        for (name, success, error) in [
            ("Codex", "83% left", "codex offline"),
            ("Antigravity", "64%", "agy offline"),
            ("OpenCode", "85% left", "opencode offline"),
        ] {
            let expected = if failed == Some(name) { error } else { success };
            assert!(text.contains(expected), "{text}");
        }
    }
    let (footer, hits) = render_limits_footer(&mut app, 160);
    assert!(
        !footer.contains("Codex") && !footer.contains("Agy"),
        "{footer}"
    );
    assert!(hits.iter().all(|hit| hit.view == LimitsView::OpenCode));
}

#[tokio::test]
async fn harness_limits_overview_coalesces_and_follows_up_only_while_open() {
    let (_temp, root) = temp_root();
    let mut app = opencode_only_app(root.clone());
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("banked-reset");
    let limits = json!({
        "rateLimits": {"primary": {"windowDurationMins": 300, "usedPercent": 17}}
    });
    fs::write(root.join("limits.json"), limits.to_string()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut next = Instant::now() + HARNESS_LIMITS_REFRESH_INTERVAL;
    let mut service = |app: &mut TuiApp| {
        super::super::runtime::service_harness_limits_refresh(app, &tx, Instant::now(), &mut next)
    };
    for close in [true, false] {
        app.begin_harness_limits_refresh();
        app.open_limits_view(Rect::default(), LimitsView::Overview);
        assert!(!service(&mut app));
        publish_usage_limits(&mut app, vec![]);
        assert!(!app.limit_relevance.codex_read_due);
        if close {
            app.harness_limits_overlay = None;
            assert!(!service(&mut app));
        }
    }
    assert!(service(&mut app));
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    assert!(!service(&mut app));
    app.handle_tui_message(rx.recv().await.unwrap());
    assert!(!service(&mut app));
    assert!(render_to_text(&mut app, 120, 40).contains("83% left"));
    assert!(!app.limit_relevance.codex);
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    assert!(!service(&mut app));
    app.harness_limits_last_refresh = Some(Instant::now() - HARNESS_LIMITS_REFRESH_INTERVAL);
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    assert!(service(&mut app));
    app.handle_tui_message(rx.recv().await.unwrap());
    let calls = fs::read_to_string(root.join("requests.jsonl")).unwrap();
    assert_eq!(calls.lines().count(), 2);

    for entry in [
        codex_available_limit_entry(12.0, 34.0, Some(1), None),
        codex_available_limit_entry(12.0, 34.0, None, Some(1)),
        HarnessLimitEntry {
            harness: HarnessKind::Codex,
            status: HarnessLimitStatus::Error {
                message: "offline".into(),
            },
        },
    ] {
        publish_usage_limits(&mut app, vec![entry]);
        app.open_limits_view(Rect::default(), LimitsView::Overview);
        assert!(app.harness_limits_overlay.as_ref().unwrap().codex_read_due);
        app.harness_limits_overlay = None;
        assert!(!service(&mut app));
    }

    write_forgra_config(
        &root,
        r#"{"harness_profiles":{"git":{"harness":"fake_claude"}}}"#,
    );
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    assert!(service(&mut app));
    app.handle_tui_message(rx.recv().await.unwrap());
    assert!(!service(&mut app));
    let text = render_to_text(&mut app, 120, 40);
    assert!(
        text.contains("limits unavailable") && text.contains("harness_profiles.git.harness"),
        "{text}"
    );
}

#[test]
fn harness_limits_overview_passive_workspace_explains_owner_only_reads() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    let mut app = test_app(root);
    assert!(owner.owns_workspace() && !app.owns_workspace());
    app.open_limits_view(Rect::default(), LimitsView::Overview);
    let (tx, _) = mpsc::unbounded_channel();
    assert!(!app.start_harness_limits_refresh(&tx));
    app.service_antigravity_limits(&tx, Instant::now(), &CancellationToken::new());
    assert!(app.opencode_overlay_direct());
    deliver(&mut app, Ok(combined_limits()));
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (_, rows) = limits_overlay_rows(&mut app, &buffer);
    let text = rows.join("\n");
    assert_eq!(text.matches("owns this workspace").count(), 2, "{text}");
    assert!(text.contains("85% left"), "{text}");
}

#[test]
fn harness_limits_redraw_deadline_tracks_codex_and_go_without_refresh() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let epoch = OffsetDateTime::now_utc().unix_timestamp();
    app.harness_limits = vec![codex_available_limit_entry(
        100.0,
        5.0,
        Some(epoch + 180),
        None,
    )];
    let now = Instant::now();
    let first = app.next_limit_reset(now).unwrap();
    assert!(first > now + Duration::from_secs(170) && first <= now + Duration::from_secs(180));
    deliver(
        &mut app,
        Ok(limits_outcome(json!({"go": {
            "rolling": {"percent": 45, "limited": false, "resetsAt": (epoch + 60) * 1000}
        }}))),
    );
    let _guard = crate::tui::guarded_fs::forbid_io();
    let next = app.next_limit_reset(now).unwrap();
    assert!(next > now + Duration::from_secs(50) && next <= now + Duration::from_secs(60));
    assert!(!app.harness_limits_pending && !app.opencode_limits.pending());
}
