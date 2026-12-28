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
