use super::*;

#[test]
fn interactive_harness_metadata_round_trips() {
    for (harness, kind, command) in [
        (InteractiveHarness::Codex, HarnessKind::Codex, "codex"),
        (
            InteractiveHarness::Antigravity,
            HarnessKind::Antigravity,
            "agy",
        ),
    ] {
        let id = kind.harness_id();
        assert_eq!(InteractiveHarness::from_id(id), Some(harness));
        assert_eq!(harness.id(), id);
        assert_eq!(harness.label(), kind.display_name());
        assert_eq!(harness.harness_kind(), kind);
        assert_eq!(harness.command(), command);
    }
    assert_eq!(
        InteractiveHarness::from_id("agy"),
        Some(InteractiveHarness::Antigravity)
    );
    assert_eq!(
        InteractiveHarness::from_id("claude"),
        Some(InteractiveHarness::Claude)
    );
    assert_eq!(InteractiveHarness::from_id("missing"), None);

    for (preset, id, label) in [
        (InteractivePreset::Default, "default", "Default"),
        (InteractivePreset::Plan, "plan", "Plan"),
        (InteractivePreset::Review, "review", "Review"),
    ] {
        assert_eq!(InteractivePreset::from_id(id), Some(preset));
        assert_eq!(preset.id(), id);
        assert_eq!(preset.label(), label);
    }
    assert_eq!(InteractivePreset::from_id("missing"), None);
}

#[test]
fn codex_limit_percent_tone_uses_elapsed_window_pace() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(40.0, 100, Some(now + 50 * 60), false, now),
        FooterTone::Muted
    );
    assert_eq!(
        limit_percent_tone(26.0, 100, Some(now + 80 * 60), false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(31.0, 100, Some(now + 80 * 60), false, now),
        FooterTone::Error
    );
    assert_eq!(
        limit_percent_tone(9.0, 100, Some(now + 95 * 60), false, now),
        FooterTone::Muted
    );
}

#[test]
fn codex_limit_percent_tone_uses_static_fallback_without_resets_at() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(69.0, 300, None, false, now),
        FooterTone::Muted
    );
    assert_eq!(
        limit_percent_tone(70.0, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(89.0, 300, None, false, now),
        FooterTone::Warning
    );
    assert_eq!(
        limit_percent_tone(90.0, 300, None, false, now),
        FooterTone::Error
    );
}

#[test]
fn codex_limit_percent_tone_forces_red_when_rate_limit_reached() {
    let now = 1_700_000_000;

    assert_eq!(
        limit_percent_tone(0.0, 300, Some(now + 300 * 60), true, now),
        FooterTone::Error
    );
}

#[test]
fn codex_rate_limit_parser_prefers_canonical_aggregate_bucket() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": {
                        "windowDurationMins": 300,
                        "usedPercent": 4,
                        "resetsAt": 1_700_001_800_i64
                    },
                    "secondary": {
                        "windowDurationMins": 10080,
                        "usedPercent": 35,
                        "resetsAt": 1_700_604_800_i64
                    }
                }
            },
            "rateLimits": {
                "primary": {
                    "windowDurationMins": 300,
                    "usedPercent": 99,
                    "resetsAt": 2_700_001_800_i64
                },
                "secondary": {
                    "windowDurationMins": 10080,
                    "usedPercent": 99,
                    "resetsAt": 2_700_604_800_i64
                }
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    let five_hour = limits.codex_five_hour_window().unwrap();
    let weekly = limits.codex_weekly_window().unwrap();
    assert_eq!(five_hour.used_percent, 99.0);
    assert_eq!(weekly.used_percent, 99.0);
    assert_eq!(five_hour.resets_at_epoch_secs, Some(2_700_001_800));
    assert_eq!(weekly.resets_at_epoch_secs, Some(2_700_604_800));
}

#[test]
fn codex_rate_limit_parser_falls_back_when_aggregate_bucket_missing() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "secondary": { "windowDurationMins": 10080, "usedPercent": 35 },
                    "primary": { "windowDurationMins": 300, "usedPercent": 4 }
                }
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.codex_five_hour_window().unwrap().used_percent, 4.0);
    assert_eq!(limits.codex_weekly_window().unwrap().used_percent, 35.0);
}

#[test]
fn codex_rate_limit_parser_detects_rate_limit_reached_type() {
    let payload = serde_json::json!({
        "result": {
            "rateLimits": {
                "primary": { "windowDurationMins": 300, "usedPercent": 10 },
                "secondary": { "windowDurationMins": 10080, "usedPercent": 20 },
                "rateLimitReachedType": "rate_limit_reached"
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert!(limits.explicit_reached);
}

#[test]
fn opencode_go_picker_collisions_show_full_identifiers_and_search_both_names() {
    let entries = picker_entries_for_models(
        HarnessKind::OpenCode,
        vec![
            HarnessModel::plain("opencode-go/glm-5.4"),
            HarnessModel::plain("glm-5.4"),
            HarnessModel::plain("opencode-go/gpt-6-luna"),
        ],
        [],
    );
    assert_eq!(
        entries,
        [
            PickerEntry {
                label: "opencode-go/glm-5.4".to_owned(),
                value: "opencode-go/glm-5.4".to_owned(),
            },
            PickerEntry {
                label: "glm-5.4".to_owned(),
                value: "glm-5.4".to_owned(),
            },
            PickerEntry {
                label: "gpt-6-luna".to_owned(),
                value: "opencode-go/gpt-6-luna".to_owned(),
            },
        ]
    );
    let short = filter_picker_entries_for_query(entries.clone(), "glm-5");
    assert_eq!(
        short
            .iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/glm-5.4", "glm-5.4"]
    );
    let full = filter_picker_entries_for_query(entries, "opencode-go/glm");
    assert_eq!(
        full.iter()
            .map(|entry| entry.value.as_str())
            .collect::<Vec<_>>(),
        ["opencode-go/glm-5.4"]
    );
}

#[test]
fn live_chat_status_variants() {
    let mut tab = codex_session_stub("Chat");
    let palette = ThemePalette::default();
    let label = |tab: &CodexSessionTab, width| {
        tab.live_status(IconMode::Unicode, 0, palette, width)
            .map(|line| line.to_string())
            .unwrap_or_default()
    };
    assert_eq!(label(&tab, 80), "◐ Working");
    tab.active_tools = 1;
    assert_eq!(label(&tab, 80), "◐ Working · 1 tool");
    tab.active_tools = 3;
    for (width, expected) in [
        (19, "◐ Working · 3 tools"),
        (18, "◐ Working · 3"),
        (12, "◐ 3"),
        (2, "◐"),
        (0, ""),
    ] {
        assert_eq!(label(&tab, width), expected);
    }
    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        for frame in 0..4 {
            let line = tab.live_status(mode, frame, palette, 80).unwrap();
            assert_eq!(
                line.spans[0].content,
                super::super::tui_running_status_icon(mode, frame)
            );
            for index in [0, 2] {
                let style = line.spans[index].style;
                assert_eq!(style.fg, Some(palette.accent));
                assert!(style.add_modifier.contains(Modifier::BOLD));
            }
            assert_eq!(line.spans[1].style.fg, Some(palette.text));
        }
    }
    let mut options = codex_launch_options("");
    options.compact = true;
    tab.active_options = Some(options);
    assert_eq!(label(&tab, 80), "◐ Compacting");
    tab.pending_question = Some(codex_session_pending_question_stub());
    assert_eq!(label(&tab, 80), "? Waiting for input");
    assert_eq!(label(&tab, 10), "?");
    tab.cancellation_token.cancel();
    assert_eq!(label(&tab, 80), "◐ Stopping");
    tab.status = CodexSessionStatus::Idle;
    assert_eq!(label(&tab, 80), "");
    tab.status = CodexSessionStatus::Failed("failed".into());
    assert_eq!(label(&tab, 80), "");
}

#[test]
fn interactive_key_encoding() {
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(vec![3])
    );
    assert_eq!(
        encode_key_for_pty(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        Some(b"\x1b[D".to_vec())
    );
}
