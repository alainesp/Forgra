use super::*;
use crate::antigravity_limits::Snapshot;

fn snapshot() -> Snapshot {
    serde_json::from_value(json!({
        "model": {"id": "Gemini 4 Neon (XHigh)"},
        "quota": {
            "gemini-5h": {"remaining_fraction": 0.82, "reset_in_seconds": 180},
            "gemini-weekly": {"remaining_fraction": 0.64, "reset_time": "2099-12-31T16:00:00Z"},
            "gemini-argon-wtu-weekly": {"remaining_fraction": 0.93},
            "3p-5h": {"remaining_fraction": 0.15},
            "3p-weekly": {"remaining_fraction": 0.39}
        }
    }))
    .unwrap()
}

fn select_chat(app: &mut TuiApp, model: Option<&str>) {
    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer
        .targets
        .entry(InteractiveHarness::Antigravity)
        .or_default()
        .model = model.map(str::to_owned);
}

fn models_footer(app: &mut TuiApp, now: i64) -> Vec<String> {
    app.sync_limit_relevance();
    app.agy_limits.footer_entries(now)
}

#[test]
fn antigravity_limits_unknown_model_stale_failure_and_reset() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_chat(&mut app, Some("Mystery Model"));
    // The provider is in live demand even though the model resolves to no
    // known group, so the footer shows one provider-level state.
    assert_eq!(models_footer(&mut app, 100), ["Agy loading"]);
    assert!(
        app.limit_relevance
            .provider_relevant(HarnessKind::Antigravity)
    );
    app.agy_limits
        .finish(Err("workspace trust required".into()), 100);
    assert_eq!(models_footer(&mut app, 100), ["Agy unavailable"]);
    app.agy_limits.finish(Ok(snapshot()), 100);
    assert_eq!(models_footer(&mut app, 100), ["Agy unavailable"]);
    select_chat(&mut app, Some("Gemini"));
    app.agy_limits.finish(Err("please sign in".into()), 210);
    assert!(models_footer(&mut app, 279).contains(&"Agy 5h 82% wk 64% stale".into()));
    assert!(models_footer(&mut app, 280).contains(&"Agy 5h reset wk 64% stale".into()));
    select_chat(&mut app, Some("Mystery Model"));
    app.sync_limit_relevance();
    let lines = app
        .agy_limits
        .detail_rows(280)
        .into_iter()
        .map(|row| {
            row.into_line(ThemePalette::default(), Default::default())
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    for expected in [
        "Mystery Model",
        "Stale balances: 3m ago",
        "please sign in",
        "\n3rdParty\n",
        "\nGemini\n",
        "\nArgon\n",
        "  5h      reset  (resets now)",
        "  weekly    64%  (resets in ",
        "  weekly    93%  reset unavailable",
    ] {
        assert!(lines.contains(expected), "missing {expected} in {lines}");
    }
    assert!(!lines.contains("82%"));
    assert!(!lines.contains("2099-12-31T16:00:00Z"));
    assert!(!lines.contains("1970-01-01T"));

    let four_days_before_reset = time::macros::datetime!(2099-12-27 16:00 UTC).unix_timestamp();
    assert!(
        app.agy_limits
            .detail_rows(four_days_before_reset)
            .into_iter()
            .any(|row| row
                .into_line(ThemePalette::default(), Default::default())
                .to_string()
                == "  weekly    64%  (resets in 4d)")
    );
}

#[test]
fn antigravity_limits_align_detail_columns_across_groups_in_terminal_cells() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    select_chat(&mut app, Some("Claude Opus"));
    let sample = serde_json::from_value(json!({"quota": {
        "3p-5h": {"remaining_fraction": 0.30, "reset_in_seconds": 14400},
        "3p-weekly": {"remaining_fraction": 0.68, "reset_in_seconds": 518400},
        "gemini-5h": {"remaining_fraction": 0.05},
        "gemini-weekly": {"remaining_fraction": 1.0},
        "gemini-argon-wtu-5h": {"disabled": true, "reset_in_seconds": 14400},
        "gemini-argon-wtu-weekly": {"remaining_amount": 12.5},
        "gemini-argon-wtu-長時間枠": {}
    }}))
    .unwrap();
    app.agy_limits.finish(Ok(sample), 100);
    assert_eq!(models_footer(&mut app, 100), ["Agy 3P 5h 30% wk 68%"]);

    let rows: Vec<_> = app
        .agy_limits
        .detail_rows(100)
        .into_iter()
        .map(|row| {
            row.into_line(ThemePalette::default(), Default::default())
                .to_string()
        })
        .collect();
    assert_eq!(
        &rows[1..],
        [
            "3rdParty",
            "  5h                30%  (resets in 4h)",
            "  weekly            68%  (resets in 6d)",
            "Gemini",
            "  5h                 5%  reset unavailable",
            "  weekly           100%  reset unavailable",
            "Argon",
            "  5h        disabled     (resets in 4h)",
            "  weekly           12.5  reset unavailable",
            "  長時間枠  unavailable  reset unavailable",
        ]
    );
}
