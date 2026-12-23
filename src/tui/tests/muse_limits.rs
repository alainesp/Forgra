use super::*;
use crate::muse::usage::Allowance;

fn select_muse(app: &mut TuiApp) {
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Muse;
}

fn fresh_muse_reading() -> Allowance {
    let now_ms = crate::muse::usage::now();
    Allowance::fixture(
        Some("Pro"),
        now_ms,
        Some((25.0, now_ms + 3_600_000)),
        Some((42.0, now_ms + 86_400_000)),
    )
}

fn render_limits_footer(app: &mut TuiApp, width: u16) -> (String, Vec<FooterFieldHit>) {
    let text = render_to_text(app, width, 16);
    let hits = app.layout.footer_field_hits.clone();
    (text.lines().last().unwrap().to_owned(), hits)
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
    app.muse_limits.set_state_for_test(Some(muse), false, false);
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
    app.muse_limits.set_state_for_test(Some(muse), false, false);
    app.open_limits_view(Rect::new(2, 14, 18, 1), LimitsView::Muse);
    let buffer = render_to_buffer(&mut app, 120, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Muse Harness Limits"), "{text}");
    let (popup, rows) = limits_overlay_rows(&mut app, &buffer);
    let rows_text = rows.join("\n");
    assert!(rows_text.contains("Tier: Pro"), "{rows:?}");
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

fn overview_fixtures(app: &mut TuiApp) {
    app.harness_limits = vec![codex_available_limit_entry(17.0, 21.0, None, None)];
    app.agy_limits.finish(
        Ok(serde_json::from_value(json!({"quota": {
            "gemini-weekly": {"remaining_fraction": 0.64}
        }}))
        .unwrap()),
        now_epoch_secs(),
    );
    let outcome = crate::opencode_limits::parse_usage(
        &serde_json::to_vec(&json!({
            "location": {},
            "data": {"go": {"rolling": {"percent": 15, "limited": false}}}
        }))
        .unwrap(),
    );
    let now = Instant::now();
    let generation = app.opencode_limits.begin_refresh(now);
    app.opencode_limits
        .finish(generation, Ok(outcome), now, now_epoch_secs());
    let now_ms = crate::muse::usage::now();
    let reading = Allowance::fixture(
        Some("Pro"),
        now_ms - 120_000,
        Some((25.0, now_ms + 5_700_000 + 5_000)),
        Some((42.0, now_ms + 273_600_000 + 5_000)),
    );
    app.muse_limits
        .set_state_for_test(Some(reading), false, false);
}

fn open_overview_from_palette(app: &mut TuiApp) {
    let entries = app.palette_entries("harness limits");
    let (selected, entry) = entries
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.label == "Harness Limits")
        .unwrap();
    assert_eq!(entry.label, "Harness Limits");
    app.command_palette = Some(CommandPalette {
        query: "harness limits".into(),
        selected,
    });
    let (tx, _) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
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
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);
}

#[test]
fn muse_overview_section_is_conditional_ordered_and_matches_dedicated_rows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Codex;
    let mut muse_chat = InteractiveSessionRecord::new(
        InteractiveHarness::Muse,
        "Muse chat".into(),
        app.base_dir.clone(),
        None,
        vec![],
        vec![],
        1,
    );
    muse_chat.push_running_turn(Some("muse-fixture".into()), None);
    app.interactive_sessions.push(muse_chat);
    app.sync_limit_relevance();
    assert!(app.limit_relevance.muse);
    overview_fixtures(&mut app);
    app.footer_config.fields.clear();
    app.footer_config.right_fields.clear();

    app.open_limits_view(Rect::default(), LimitsView::Muse);
    let dedicated_buffer = render_to_buffer(&mut app, 170, 40);
    let (_, dedicated_rows) = limits_overlay_rows(&mut app, &dedicated_buffer);
    let dedicated: Vec<String> = dedicated_rows
        .iter()
        .map(|row| row.trim_end().to_owned())
        .collect();
    assert!(dedicated.iter().any(|row| row == "Tier: Pro"));
    assert!(dedicated.iter().any(|row| row.contains("75% left")));
    assert!(dedicated.iter().any(|row| row.contains("58% left")));

    open_overview_from_palette(&mut app);
    let overview_buffer = render_to_buffer(&mut app, 170, 60);
    let (_, overview_rows) = limits_overlay_rows(&mut app, &overview_buffer);
    let headings: Vec<_> = overview_rows
        .iter()
        .map(|row| row.trim())
        .filter(|row| matches!(*row, "Codex Usage" | "Muse" | "Antigravity" | "OpenCode"))
        .collect();
    assert_eq!(
        headings,
        ["Codex Usage", "Muse", "Antigravity", "OpenCode"],
        "{overview_rows:?}"
    );
    let overview = overview_buffer_to_text(&overview_buffer);
    assert!(overview.contains("83% left"), "{overview}");
    assert!(overview.contains("64%"), "{overview}");
    assert!(overview.contains("85% left"), "{overview}");
    assert!(overview.contains("75% left"), "{overview}");
    assert!(overview.contains("58% left"), "{overview}");

    let muse_index = overview_rows
        .iter()
        .position(|row| row.trim() == "Muse")
        .unwrap();
    assert!(
        overview_rows[muse_index - 1].trim().is_empty(),
        "{:?}",
        overview_rows[muse_index - 1]
    );
    let antigravity_index = overview_rows
        .iter()
        .position(|row| row.trim() == "Antigravity")
        .unwrap();
    assert!(overview_rows[antigravity_index - 1].trim().is_empty());
    let overview_muse: Vec<String> = overview_rows[muse_index + 1..antigravity_index - 1]
        .iter()
        .map(|row| row.trim_end().to_owned())
        .collect();
    assert_eq!(overview_muse, dedicated[..]);

    app.interactive_sessions
        .retain(|session| session.harness != InteractiveHarness::Muse);
    app.command_palette = None;
    open_overview_from_palette(&mut app);
    let buffer = render_to_buffer(&mut app, 170, 60);
    let (_, rows) = limits_overlay_rows(&mut app, &buffer);
    let headings: Vec<_> = rows
        .iter()
        .map(|row| row.trim())
        .filter(|row| matches!(*row, "Codex Usage" | "Muse" | "Antigravity" | "OpenCode"))
        .collect();
    assert_eq!(
        headings,
        ["Codex Usage", "Antigravity", "OpenCode"],
        "{rows:?}"
    );
    let text = overview_buffer_to_text(&buffer);
    assert!(!text.contains("Muse"), "{text}");
    assert!(text.contains("83% left"));
    assert!(text.contains("64%"));
    assert!(text.contains("85% left"));
}

fn overview_buffer_to_text(buffer: &Buffer) -> String {
    (0..buffer.area.height)
        .map(|y| buffer_row_text(buffer, y, 0, buffer.area.width))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn muse_footer_states_stale_and_passive_owner_explanations() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_muse(&mut app);
    app.sync_limit_relevance();
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    let now_ms = crate::muse::usage::now();

    app.muse_limits.set_state_for_test(None, true, false);
    let (footer, _) = render_limits_footer(&mut app, 120);
    assert!(footer.contains("Muse loading"), "{footer}");
    assert!(!footer.contains("(stale)"), "{footer}");

    app.muse_limits.set_state_for_test(None, false, true);
    let (footer, _) = render_limits_footer(&mut app, 120);
    assert!(footer.contains("Muse unavailable"), "{footer}");
    assert!(!footer.contains("(stale)"), "{footer}");
    app.open_limits_view(Rect::default(), LimitsView::Muse);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Muse unavailable"), "{text}");

    let stale_reading = Allowance::fixture(
        Some("Pro"),
        now_ms - 120_000,
        Some((25.0, now_ms + 3_600_000)),
        Some((42.0, now_ms + 86_400_000)),
    );
    app.muse_limits
        .set_state_for_test(Some(stale_reading), false, true);
    let (footer, _) = render_limits_footer(&mut app, 120);
    assert!(footer.contains("Muse 5h 75% wk 58% (stale)"), "{footer}");
    app.open_limits_view(Rect::default(), LimitsView::Muse);
    let buffer = render_to_buffer(&mut app, 120, 30);
    let (_, rows) = limits_overlay_rows(&mut app, &buffer);
    let text = rows.join("\n");
    assert!(text.contains("Refreshed: 2m ago"), "{text}");
    assert!(text.contains("Stale limits"), "{text}");
    assert!(text.contains("75% left"), "{text}");
    assert!(text.contains("58% left"), "{text}");

    drop(app);
    let owner = test_app(root.clone());
    let mut passive = test_app(root.clone());
    assert!(owner.owns_workspace() && !passive.owns_workspace());
    select_muse(&mut passive);
    passive.sync_limit_relevance();
    assert!(passive.limit_relevance.muse);
    passive.open_limits_view(Rect::default(), LimitsView::Muse);
    let text = render_to_text(&mut passive, 120, 30);
    assert!(text.contains("Muse Harness Limits"), "{text}");
    assert!(text.contains(OWNER_LIMITS_UNAVAILABLE), "{text}");
    assert!(!text.contains("75% left"), "{text}");
    passive.open_limits_view(Rect::default(), LimitsView::Overview);
    let buffer = render_to_buffer(&mut passive, 140, 40);
    let (_, rows) = limits_overlay_rows(&mut passive, &buffer);
    let text = rows.join("\n");
    assert!(text.contains("Muse"), "{text}");
    assert!(text.contains(OWNER_LIMITS_UNAVAILABLE), "{text}");
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(!passive.service_muse_limits(&tx, Instant::now()));
    assert!(!passive.muse_limits.pending());
    assert!(rx.try_recv().is_err());
    drop(owner);
    drop(passive);

    let (_temp2, root2) = temp_root();
    let mut irrelevant = test_app(root2);
    irrelevant.composer.mode = ComposerMode::Interactive;
    irrelevant.composer.interactive_harness = InteractiveHarness::Codex;
    irrelevant.sync_limit_relevance();
    assert!(!irrelevant.limit_relevance.muse);
    irrelevant.muse_limits.next = Some(Instant::now() + Duration::from_secs(600));
    irrelevant.open_limits_view(Rect::default(), LimitsView::Muse);
    assert!(irrelevant.muse_limits.next.is_some());
    let text = render_to_text(&mut irrelevant, 120, 30);
    assert!(text.contains("Muse unavailable"), "{text}");
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(!irrelevant.service_muse_limits(&tx, Instant::now()));
    assert!(!irrelevant.muse_limits.pending());
    assert!(rx.try_recv().is_err());
    drop(irrelevant);

    let (_temp3, root3) = temp_root();
    let mut owner_app = test_app(root3);
    select_muse(&mut owner_app);
    owner_app.sync_limit_relevance();
    owner_app.harness_limits_last_refresh = Some(Instant::now() - HARNESS_LIMITS_REFRESH_INTERVAL);
    owner_app.open_limits_view(Rect::default(), LimitsView::Muse);
    let overlay = owner_app.harness_limits_overlay.as_ref().unwrap();
    assert!(!overlay.codex_read_due);
    assert!(!owner_app.agy_limits.shows_in(LimitsView::Muse));
    assert!(!owner_app.opencode_limits.shows_in(LimitsView::Muse));
    assert!(!owner_app.opencode_limits.pending());
}

#[test]
fn muse_overlay_narrow_wrap_resize_scroll_dismiss_and_reopen() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    select_muse(&mut app);
    app.sync_limit_relevance();
    let now_ms = crate::muse::usage::now();
    let long_tier = "Enterprise Team with a deliberately long tier name for wrapping";
    let reading = Allowance::fixture(
        Some(long_tier),
        now_ms,
        Some((25.0, now_ms + 3_600_000)),
        Some((42.0, now_ms + 86_400_000)),
    );
    app.muse_limits
        .set_state_for_test(Some(reading), false, false);
    app.open_limits_view(Rect::new(1, 8, 20, 1), LimitsView::Muse);
    let buffer = render_to_buffer(&mut app, 32, 10);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Muse Harness Limits"), "{text}");
    assert!(text.contains("Tier:"), "{text}");
    assert!(text.contains("75% left") || text.contains("75%"), "{text}");
    let overlay = app.harness_limits_overlay.as_ref().unwrap().clone();
    assert!(overlay.max_scroll > 0, "{overlay:?}");
    let overlay_area = overlay.area.unwrap();
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
    };
    key(&mut app, KeyCode::Down);
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 1);
    key(&mut app, KeyCode::PageDown);
    let max_scroll = {
        let overlay = app.harness_limits_overlay.as_ref().unwrap();
        assert_eq!(
            overlay.scroll,
            overlay.max_scroll.min(1 + overlay.viewport_rows)
        );
        assert!(overlay.scroll >= 1);
        overlay.max_scroll
    };
    key(&mut app, KeyCode::End);
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().scroll,
        max_scroll
    );
    key(&mut app, KeyCode::Home);
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);
    key(&mut app, KeyCode::Up);
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollDown,
        overlay_area.x,
        overlay_area.y,
    ));
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().scroll,
        max_scroll.min(3)
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::ScrollUp,
        overlay_area.x,
        overlay_area.y,
    ));
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);

    key(&mut app, KeyCode::End);
    let scrolled = app.harness_limits_overlay.as_ref().unwrap().scroll;
    assert!(scrolled > 0);
    let text = render_to_text(&mut app, 80, 30);
    assert!(text.contains("Muse Harness Limits"));
    let resized = app.harness_limits_overlay.as_ref().unwrap().clone();
    assert!(resized.scroll <= resized.max_scroll);
    assert!(resized.max_scroll < scrolled);
    assert!(text.contains(long_tier) || text.contains("Enterprise Team"));
    assert!(text.contains("resets in"));

    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Esc);
    assert!(app.harness_limits_overlay.is_none());
    app.open_limits_view(Rect::new(1, 28, 20, 1), LimitsView::Muse);
    let _ = render_to_text(&mut app, 80, 30);
    assert_eq!(app.harness_limits_overlay.as_ref().unwrap().scroll, 0);
    let area = app
        .harness_limits_overlay
        .as_ref()
        .unwrap()
        .area
        .expect("overlay area");
    assert!(!point_in_rect(0, 0, area));
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0));
    assert!(app.harness_limits_overlay.is_none());
}

#[test]
fn muse_open_views_request_only_eligible_reads() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_muse(&mut app);
    app.sync_limit_relevance();
    let now_ms = crate::muse::usage::now();
    let future = Instant::now() + Duration::from_secs(600);

    for view in [
        LimitsView::Codex,
        LimitsView::Antigravity,
        LimitsView::OpenCode,
    ] {
        app.muse_limits.set_state_for_test(None, false, false);
        app.muse_limits.next = Some(future);
        app.open_limits_view(Rect::default(), view);
        assert_eq!(app.muse_limits.next, Some(future), "{view:?}");
    }

    for view in [LimitsView::Overview, LimitsView::Muse] {
        app.muse_limits.set_state_for_test(None, false, false);
        app.muse_limits.next = Some(future);
        app.open_limits_view(Rect::default(), view);
        assert!(app.muse_limits.next.is_none(), "missing {view:?}");

        let fresh = Allowance::fixture(None, now_ms, Some((25.0, now_ms + 3_600_000)), None);
        app.muse_limits
            .set_state_for_test(Some(fresh), false, false);
        app.muse_limits.next = Some(future);
        app.open_limits_view(Rect::default(), view);
        assert_eq!(app.muse_limits.next, Some(future), "fresh {view:?}");

        let fresh = Allowance::fixture(None, now_ms, Some((25.0, now_ms + 3_600_000)), None);
        app.muse_limits.set_state_for_test(Some(fresh), false, true);
        app.muse_limits.next = Some(future);
        app.open_limits_view(Rect::default(), view);
        assert!(app.muse_limits.next.is_none(), "failed {view:?}");

        let stale = Allowance::fixture(
            None,
            now_ms - 300_001,
            Some((25.0, now_ms + 3_600_000)),
            None,
        );
        app.muse_limits
            .set_state_for_test(Some(stale), false, false);
        app.muse_limits.next = Some(future);
        app.open_limits_view(Rect::default(), view);
        assert!(app.muse_limits.next.is_none(), "stale {view:?}");

        let partially_expired = Allowance::fixture(
            None,
            now_ms,
            Some((25.0, now_ms)),
            Some((42.0, now_ms + 3_600_000)),
        );
        app.muse_limits
            .set_state_for_test(Some(partially_expired), false, false);
        app.muse_limits.next = Some(future);
        app.open_limits_view(Rect::default(), view);
        assert!(app.muse_limits.next.is_none(), "expired {view:?}");

        app.muse_limits.set_state_for_test(None, true, false);
        app.muse_limits.next = None;
        app.open_limits_view(Rect::default(), view);
        assert!(app.muse_limits.pending(), "pending {view:?}");
        assert!(app.muse_limits.next.is_none(), "pending next {view:?}");
    }
    drop(app);

    let owner = test_app(root.clone());
    let mut passive = test_app(root.clone());
    assert!(owner.owns_workspace() && !passive.owns_workspace());
    select_muse(&mut passive);
    passive.sync_limit_relevance();
    assert!(passive.limit_relevance.muse);
    for view in [LimitsView::Overview, LimitsView::Muse] {
        passive.muse_limits.set_state_for_test(None, false, false);
        passive.muse_limits.next = Some(future);
        passive.open_limits_view(Rect::default(), view);
        assert_eq!(passive.muse_limits.next, Some(future), "passive {view:?}");
    }
    drop(owner);
    drop(passive);

    let (_temp2, root2) = temp_root();
    let mut irrelevant = test_app(root2);
    irrelevant.composer.mode = ComposerMode::Interactive;
    irrelevant.composer.interactive_harness = InteractiveHarness::Codex;
    irrelevant.sync_limit_relevance();
    assert!(!irrelevant.limit_relevance.muse);
    for view in [LimitsView::Overview, LimitsView::Muse] {
        irrelevant
            .muse_limits
            .set_state_for_test(None, false, false);
        irrelevant.muse_limits.next = Some(future);
        irrelevant.open_limits_view(Rect::default(), view);
        assert_eq!(
            irrelevant.muse_limits.next,
            Some(future),
            "irrelevant {view:?}"
        );
    }
}

#[tokio::test]
async fn muse_service_reads_only_owner_relevant_views_and_starts_once() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    select_muse(&mut app);
    app.sync_limit_relevance();
    app.open_limits_view(Rect::default(), LimitsView::Muse);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let now = Instant::now();
    assert!(app.service_muse_limits(&tx, now));
    assert!(app.muse_limits.pending());
    assert!(!app.service_muse_limits(&tx, now));
    let message = rx.recv().await.unwrap();
    assert!(message.effects().redraw);
    let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(generation, _)) = message else {
        panic!("expected Muse limits refresh");
    };
    let reading = fresh_muse_reading();
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(
        generation,
        Some(reading),
    )));
    assert!(!app.muse_limits.pending());
    assert!(app.muse_limits.has_snapshot());
    assert!(!app.service_muse_limits(&tx, Instant::now()));
    drop(app);

    let owner = test_app(root.clone());
    let mut passive = test_app(root.clone());
    assert!(owner.owns_workspace() && !passive.owns_workspace());
    select_muse(&mut passive);
    passive.sync_limit_relevance();
    let (passive_tx, mut passive_rx) = mpsc::unbounded_channel();
    assert!(!passive.service_muse_limits(&passive_tx, Instant::now()));
    assert!(!passive.muse_limits.pending());
    assert!(passive_rx.try_recv().is_err());
    drop(owner);
    drop(passive);

    let (_temp2, root2) = temp_root();
    let mut irrelevant = test_app(root2);
    irrelevant.composer.mode = ComposerMode::Interactive;
    irrelevant.composer.interactive_harness = InteractiveHarness::Codex;
    irrelevant.sync_limit_relevance();
    let (irrelevant_tx, mut irrelevant_rx) = mpsc::unbounded_channel();
    assert!(!irrelevant.service_muse_limits(&irrelevant_tx, Instant::now()));
    assert!(!irrelevant.muse_limits.pending());
    assert!(irrelevant_rx.try_recv().is_err());
}

#[test]
fn muse_redraw_deadlines_compete_with_other_providers() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_muse(&mut app);
    app.sync_limit_relevance();
    let wall_ms = (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64;
    let wall_secs = wall_ms.div_euclid(1000);

    app.harness_limits = vec![codex_available_limit_entry(
        10.0,
        10.0,
        Some(wall_secs + 180),
        None,
    )];
    let muse_early = Allowance::fixture(
        None,
        wall_ms,
        Some((25.0, wall_ms + 2_000)),
        Some((25.0, wall_ms + 300_000)),
    );
    app.muse_limits
        .set_state_for_test(Some(muse_early), false, false);
    let now = Instant::now();
    let deadline = app.next_limit_reset(now).unwrap();
    let delay = deadline.duration_since(now);
    assert!(delay <= Duration::from_millis(2_100), "{delay:?}");
    assert!(delay > Duration::from_millis(1_500), "{delay:?}");

    let muse_late = Allowance::fixture(None, wall_ms, Some((25.0, wall_ms + 300_000)), None);
    app.muse_limits
        .set_state_for_test(Some(muse_late), false, false);
    let now = Instant::now();
    let deadline = app.next_limit_reset(now).unwrap();
    assert!(deadline > now + Duration::from_secs(170));
    assert!(deadline <= now + Duration::from_secs(181));

    let expired = Allowance::fixture(
        None,
        wall_ms - 10_000,
        Some((25.0, wall_ms - 5_000)),
        Some((42.0, wall_ms - 1_000)),
    );
    app.muse_limits
        .set_state_for_test(Some(expired.clone()), false, false);
    app.muse_limits.next = Some(Instant::now() + Duration::from_secs(600));
    let now = Instant::now();
    let deadline = app.next_limit_reset(now).unwrap();
    assert!(deadline > now + Duration::from_secs(170));
    assert!(deadline <= now + Duration::from_secs(181));
    let (tx, mut rx) = mpsc::unbounded_channel();
    assert!(!app.service_muse_limits(&tx, now));
    assert!(!app.muse_limits.pending());
    assert!(rx.try_recv().is_err());

    app.harness_limits.clear();
    assert!(app.next_limit_reset(now).is_none());
    let unrepresentable = Allowance::fixture(
        None,
        wall_ms,
        Some((25.0, i64::MAX)),
        Some((42.0, i64::MAX)),
    );
    app.muse_limits
        .set_state_for_test(Some(unrepresentable), false, false);
    assert!(app.next_limit_reset(now).is_none());
    app.harness_limits = vec![codex_available_limit_entry(
        10.0,
        10.0,
        Some(wall_secs + 180),
        None,
    )];
    let deadline = app.next_limit_reset(now).unwrap();
    assert!(deadline > now + Duration::from_secs(170));
    assert!(deadline <= now + Duration::from_secs(181));
}

#[tokio::test]
async fn muse_footer_dialog_input_publication_failure_invalidation_and_reset_without_io() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    let mut app = test_app(root);
    select_muse(&mut app);
    app.sync_limit_relevance();
    assert!(app.limit_relevance.muse);
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    let now_ms = crate::muse::usage::now();
    let first = Allowance::fixture(
        Some("Pro"),
        now_ms,
        Some((25.0, now_ms + 3_600_000)),
        Some((42.0, now_ms + 86_400_000)),
    );
    let replacement =
        Allowance::fixture(Some("Team"), now_ms, Some((50.0, now_ms + 3_600_000)), None);
    app.muse_limits
        .set_state_for_test(Some(first), false, false);
    app.muse_limits.next = Some(Instant::now() + Duration::from_secs(600));
    reset_projection_load_counts();

    let guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 160, 16);
        let footer = buffer_row_text(&buffer, 15, 0, 160);
        assert!(footer.contains("Muse 5h 75% wk 58%"), "{footer}");
    }
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.view == LimitsView::Muse && hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("Muse footer hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x + hit.area.width / 2,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.harness_limits_overlay.as_ref().unwrap().view,
        LimitsView::Muse
    );
    let buffer = render_to_buffer(&mut app, 160, 36);
    let (_, rows) = limits_overlay_rows(&mut app, &buffer);
    let text = rows.join("\n");
    assert!(text.contains("Tier: Pro"), "{text}");
    assert!(text.contains("75% left"), "{text}");
    assert!(text.contains("58% left"), "{text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.harness_limits_overlay.is_none());

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("Muse"), "{text}");

    app.muse_limits.next = None;
    let started = app.service_muse_limits(&app_tx, Instant::now());
    assert!(started);
    assert!(app.muse_limits.pending());
    let held_back_text = render_to_text(&mut app, 160, 36);
    assert!(held_back_text.contains("Muse"), "{held_back_text}");
    app.handle_key(
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    drop(guard);

    let message = app_rx.recv().await.unwrap();
    assert!(message.effects().redraw);
    let TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(generation, _)) = message else {
        panic!("expected Muse limits publication");
    };
    let _guard = super::super::guarded_fs::forbid_io();
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::MuseLimits(
        generation,
        Some(replacement),
    )));
    assert!(!app.muse_limits.pending());
    let footer = render_to_text(&mut app, 160, 36);
    assert!(footer.contains("Muse 5h 50%"), "{footer}");
    assert!(!footer.contains("(stale)"), "{footer}");
    drop(_guard);

    app.muse_limits.next = None;
    let _guard = super::super::guarded_fs::forbid_io();
    assert!(app.service_muse_limits(&app_tx, Instant::now()));
    assert!(app.muse_limits.pending());
    drop(_guard);
    let failure = app_rx.recv().await.unwrap();
    assert!(failure.effects().redraw);
    let _guard = super::super::guarded_fs::forbid_io();
    app.handle_tui_message(failure);
    assert!(!app.muse_limits.pending());
    assert!(app.muse_limits.has_snapshot());
    let buffer = render_to_buffer(&mut app, 160, 36);
    let footer = buffer_row_text(&buffer, 35, 0, 160);
    assert!(footer.contains("(stale)"), "{footer}");
    app.open_limits_view(Rect::default(), LimitsView::Muse);
    let buffer = render_to_buffer(&mut app, 160, 36);
    let (_, rows) = limits_overlay_rows(&mut app, &buffer);
    let text = rows.join("\n");
    assert!(text.contains("50% left"), "{text}");
    assert!(text.contains("Stale limits"), "{text}");

    app.composer.interactive_harness = InteractiveHarness::Codex;
    let text = render_to_text(&mut app, 160, 36);
    assert!(text.contains("Muse unavailable"), "{text}");
    assert!(!app.muse_limits.has_snapshot());
    assert!(!app.muse_limits.pending());

    app.composer.interactive_harness = InteractiveHarness::Muse;
    let _ = render_to_text(&mut app, 160, 36);
    app.muse_limits.set_state_for_test(
        Some(Allowance::fixture(
            None,
            now_ms,
            Some((25.0, now_ms - 1_000)),
            Some((42.0, now_ms - 500)),
        )),
        false,
        false,
    );
    app.muse_limits.next = Some(Instant::now() + Duration::from_secs(600));
    let expired = render_to_text(&mut app, 160, 36);
    assert!(expired.contains("Muse 5h reset wk reset"), "{expired}");
    assert!(app.next_limit_reset(Instant::now()).is_none());
    let pending_before = app.muse_limits.pending();
    assert!(!app.service_muse_limits(&app_tx, Instant::now()));
    assert_eq!(app.muse_limits.pending(), pending_before);
    assert_eq!(projection_load_count(), 0);
}
