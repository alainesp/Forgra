use super::*;
use crate::muse::usage::Allowance;
use crate::tui::harness_limits::MuseLimitsOutcome;

fn select_muse(app: &mut TuiApp) {
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Muse;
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

fn row_fragment_column(row: &str, fragment: &str) -> usize {
    let offset = row
        .find(fragment)
        .unwrap_or_else(|| panic!("missing fragment {fragment:?} in {row:?}"));
    UnicodeWidthStr::width(&row[..offset])
}

fn provider_app(root: Utf8PathBuf) -> TuiApp {
    let mut app = test_app(root.clone());
    select_muse(&mut app);
    for (harness, model) in [
        (InteractiveHarness::Codex, "gpt"),
        (InteractiveHarness::Antigravity, "Gemini"),
        (InteractiveHarness::OpenCode, "opencode/fixture-model"),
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
    let outcome = crate::opencode_limits::parse_usage(
        &serde_json::to_vec(&json!({
            "location": {},
            "data": {"go": {
                "rolling": {"percent": 72, "limited": false},
                "weekly": {"percent": 92, "limited": false}
            }}
        }))
        .unwrap(),
    );
    let now = Instant::now();
    let generation = app.opencode_limits.begin_refresh(now);
    app.opencode_limits
        .finish(generation, Ok(outcome), now, now_epoch_secs());
    let now_ms = crate::muse::usage::now();
    let muse = Allowance::fixture(
        Some("Pro"),
        now_ms,
        Some((70.0, now_ms + 40 * 24 * 3_600_000)),
        Some((90.0, now_ms + 40 * 24 * 3_600_000)),
    );
    app.sync_limit_relevance();
    assert!(app.limit_relevance.muse);
    assert!(app.limit_relevance.codex);
    assert!(app.limit_relevance.opencode);
    app.muse_limits
        .set_state_for_test(Some(muse), false, MuseLimitsOutcome::Reading);
    app
}

fn now_epoch_secs() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

#[test]
fn muse_footer_hit_targets_and_styles_across_providers_and_layouts() {
    let (_temp, root) = temp_root();
    let mut app = provider_app(root);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    let muse_text = "Muse 5h 30% wk 10%";
    let offsets = [0usize, 4, 7, 8, 9, 10, 11, 14, 15, 16, 17];
    for (left, right) in [(false, true), (true, false), (true, true)] {
        app.footer_config.fields.clear();
        app.footer_config.right_fields.clear();
        if left {
            app.footer_config.fields.push(FooterField::HarnessLimits);
        }
        if right {
            app.footer_config
                .right_fields
                .push(FooterField::HarnessLimits);
        }
        let buffer = render_to_buffer(&mut app, 180, 16);
        let footer_row = buffer_row_text(&buffer, 15, 0, 180);
        let hits = app.layout.footer_field_hits.clone();
        let muse_hits: Vec<_> = hits
            .iter()
            .filter(|hit| hit.view == LimitsView::Muse)
            .copied()
            .collect();
        assert_eq!(
            muse_hits.len(),
            if left && right { 2 } else { 1 },
            "left={left} right={right}: {hits:?}"
        );
        let footer = footer_row.trim_end();
        assert!(footer.contains("Muse 5h 30% wk 10%"), "{footer}");
        assert!(footer.contains("Codex 5h 30% wk 10%"), "{footer}");
        assert!(footer.contains("Agy 5h 29% wk 9%"), "{footer}");
        assert!(footer.contains("OpenCode Go 5h 28% wk 8%"), "{footer}");
        let muse_order = footer.find("Muse").unwrap();
        let codex_order = footer.find("Codex").unwrap();
        let agy_order = footer.find("Agy").unwrap();
        let opencode_order = footer.find("OpenCode").unwrap();
        assert!(muse_order < codex_order && codex_order < agy_order && agy_order < opencode_order);

        for hit in &muse_hits {
            assert_eq!(hit.field, FooterField::HarnessLimits);
            assert_eq!(hit.area.width as usize, muse_text.len());
            let visible = buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width);
            assert_eq!(visible, muse_text, "{footer:?}");
            for other in &hits {
                if other.area == hit.area && other.field == hit.field && other.view == hit.view {
                    continue;
                }
                let overlaps = hit.area.x < other.area.x + other.area.width
                    && other.area.x < hit.area.x + hit.area.width
                    && hit.area.y == other.area.y;
                assert!(!overlaps, "{hit:?} overlaps {other:?}");
            }
            let warning = app.palette.footer_style(FooterTone::Warning).fg;
            let error = app.palette.footer_style(FooterTone::Error).fg;
            let muted = app.palette.footer_style(FooterTone::Muted).fg;
            for dx in 0..3 {
                assert_eq!(Some(buffer[(hit.area.x + dx, hit.area.y)].fg), muted);
            }
            for dx in 0..4 {
                assert_eq!(Some(buffer[(hit.area.x + 4 + dx, hit.area.y)].fg), muted);
            }
            for dx in 0..3 {
                assert_eq!(Some(buffer[(hit.area.x + 8 + dx, hit.area.y)].fg), warning);
            }
            for dx in 0..4 {
                assert_eq!(Some(buffer[(hit.area.x + 11 + dx, hit.area.y)].fg), muted);
            }
            for dx in 0..3 {
                assert_eq!(Some(buffer[(hit.area.x + 15 + dx, hit.area.y)].fg), error);
            }
            for offset in offsets {
                app.handle_mouse_event(mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    hit.area.x + offset as u16,
                    hit.area.y,
                ));
                let overlay = app
                    .harness_limits_overlay
                    .as_ref()
                    .expect("Muse overlay after footer click");
                assert_eq!(overlay.view, LimitsView::Muse);
                assert_eq!(overlay.anchor, hit.area);
            }
        }
    }
}

fn eligible_codex_limits() -> ProviderRateLimitDetails {
    parse_codex_rate_limit_payload(&json!({
        "rateLimits": {
            "primary": {"windowDurationMins": 300, "usedPercent": 10},
            "secondary": {"windowDurationMins": 10080, "usedPercent": 95}
        },
        "rateLimitResetCredits": {"availableCount": 1, "credits": [{
            "id": "first",
            "status": "available",
            "resetType": "codexRateLimits",
            "expiresAt": 4102444800_i64
        }]}
    }))
    .unwrap()
}

#[test]
fn muse_dialog_renders_title_columns_tier_age_resets_and_no_other_provider() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_muse(&mut app);
    app.sync_limit_relevance();
    let codex = eligible_codex_limits();
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::CodexUsage(codex, now_epoch_secs()),
    }];
    assert!(app.banked_reset_choice().is_ok());
    let now_ms = crate::muse::usage::now();
    let muse = Allowance::fixture(
        Some("Pro"),
        now_ms - 120_000,
        Some((25.0, now_ms + 5_700_000 + 5_000)),
        Some((42.0, now_ms + 273_600_000 + 5_000)),
    );
    app.muse_limits
        .set_state_for_test(Some(muse), false, MuseLimitsOutcome::Reading);
    app.open_limits_view(Rect::new(2, 14, 18, 1), LimitsView::Muse);
    let buffer = render_to_buffer(&mut app, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Muse Harness Limits"), "{text}");
    let (popup, rows) = limits_overlay_rows(&mut app, &buffer);
    let rows_text = rows.join("\n");
    assert!(!rows_text.contains("Tier:"), "{rows:?}");
    let trimmed: Vec<&str> = rows.iter().map(|row| row.trim_end()).collect();
    let refreshed_index = trimmed
        .iter()
        .position(|row| row.contains("Refreshed:"))
        .unwrap();
    assert!(
        trimmed[refreshed_index].contains("2m ago"),
        "{:?}",
        trimmed[refreshed_index]
    );
    assert_eq!(trimmed[refreshed_index + 1], "", "{trimmed:?}");
    assert_eq!(trimmed[refreshed_index + 2], "Pro", "{trimmed:?}");
    assert!(trimmed[refreshed_index + 3].contains("5h"), "{trimmed:?}");
    let tier_cell = &buffer[(popup.x + 1, popup.y + 1 + (refreshed_index + 2) as u16)];
    assert_eq!(tier_cell.fg, app.palette.accent, "{tier_cell:?}");
    assert!(tier_cell.modifier.contains(Modifier::BOLD), "{tier_cell:?}");
    let refreshed = rows.iter().find(|row| row.contains("Refreshed:")).unwrap();
    assert!(refreshed.contains("2m ago"), "{refreshed:?}");
    let five_hour = rows.iter().find(|row| row.contains("5h")).unwrap();
    let weekly = rows.iter().find(|row| row.contains("weekly")).unwrap();
    assert!(five_hour.contains("75% left"), "{five_hour:?}");
    assert!(five_hour.contains("resets in 1h 35m"), "{five_hour:?}");
    assert!(weekly.contains("58% left"), "{weekly:?}");
    assert!(weekly.contains("resets in 3d 4h"), "{weekly:?}");
    assert_eq!(row_fragment_column(five_hour, "5h"), 2);
    assert_eq!(row_fragment_column(weekly, "weekly"), 2);
    assert_eq!(
        row_fragment_column(five_hour, "75%"),
        row_fragment_column(weekly, "58%")
    );
    assert_eq!(
        row_fragment_column(five_hour, "resets"),
        row_fragment_column(weekly, "resets")
    );
    for row in &rows {
        for forbidden in [
            "Codex",
            "Antigravity",
            "OpenCode",
            "Reset Credits",
            "Use banked reset",
            "expires",
            "Agy",
            "Go",
            "Console budgets",
            "Rate Limit Reached",
        ] {
            assert!(!row.contains(forbidden), "{forbidden:?} in {row:?}");
        }
    }
    assert!(app.layout.banked_reset_hits.is_empty());
    let (tx, _) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert!(!app.confirming_banked_reset());
    assert!(popup.width > 0 && popup.height > 0);
}

#[test]
fn muse_hydrated_and_live_limits_render_and_type_without_ui_thread_io() -> anyhow::Result<()> {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    select_muse(&mut app);
    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    let now_ms = crate::muse::usage::now();
    let cached = Allowance::fixture(
        Some("Pro"),
        now_ms,
        Some((25.0, now_ms + 3_600_000)),
        Some((42.0, now_ms + 604_800_000)),
    );
    app.muse_limits = crate::tui::harness_limits::MuseLimits::from_cached(Some(cached));
    app.sync_limit_relevance();
    assert!(app.limit_relevance.muse);
    assert!(app.owns_workspace());

    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 160, 24);
        assert!(text.contains("Muse 5h 75% wk 58%"), "{text}");
        app.handle_key(
            KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        app.handle_key(
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        assert_eq!(app.composer.prompt, "hi");
    }

    let live = Allowance::fixture(
        Some("Team"),
        now_ms + 1,
        Some((50.0, now_ms + 3_600_000)),
        Some((10.0, now_ms + 604_800_000)),
    );
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::MuseLimitsObserved {
            allowance: live,
            live_msp: true,
        }));
        let text = render_to_text(&mut app, 160, 24);
        assert!(text.contains("Muse 5h 50% wk 90%"), "{text}");
        app.handle_key(
            KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE),
            &tx,
            &logs,
        )?;
        assert_eq!(app.composer.prompt, "hi!");
        let warm = render_to_text(&mut app, 160, 24);
        assert!(warm.contains("Muse 5h 50% wk 90%"), "{warm}");
    }
    Ok(())
}
