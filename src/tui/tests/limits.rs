use super::*;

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
