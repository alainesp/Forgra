use ratatui::text::Line;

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

fn rendered_detail_lines(entries: &[HarnessLimitEntry]) -> Vec<Line<'static>> {
    let palette = default_theme_palette();
    harness_limits_detail_rows(entries, false, None, None)
        .into_iter()
        .map(|row| row.into_line(palette, palette.muted_style()))
        .collect()
}

fn error_row_texts(lines: &[Line<'static>]) -> Vec<String> {
    lines
        .iter()
        .map(ToString::to_string)
        .filter(|text| text.contains("error:"))
        .collect()
}

fn codex_error_slice(lines: &[Line<'static>]) -> Vec<String> {
    let palette = default_theme_palette();
    let error_style = palette.footer_style(FooterTone::Error);
    let is_error_row = |line: &Line<'static>| {
        !line.spans.is_empty() && line.spans.iter().all(|span| span.style == error_style)
    };
    let start = lines
        .iter()
        .position(|line| is_error_row(line) && line.to_string().trim_start().starts_with("error:"));
    let Some(start) = start else {
        return Vec::new();
    };
    let mut slice = Vec::new();
    for line in &lines[start..] {
        if !is_error_row(line) {
            break;
        }
        slice.push(line.to_string());
    }
    slice
}

fn assert_error_styling(lines: &[Line<'static>], error_texts: &[String]) {
    let palette = default_theme_palette();
    let error_style = palette.footer_style(FooterTone::Error);
    let texts: Vec<String> = lines.iter().map(ToString::to_string).collect();
    for text in error_texts {
        let index = texts.iter().position(|row| row == text).unwrap();
        let line = &lines[index];
        assert!(!line.spans.is_empty(), "{text}");
        assert!(
            line.spans.iter().all(|span| span.style == error_style),
            "{text}"
        );
    }
}

fn normalized_words(texts: &[String], first_prefix: &str) -> String {
    let mut joined = String::new();
    for (index, text) in texts.iter().enumerate() {
        if index == 0 {
            joined.push_str(text.strip_prefix(first_prefix).unwrap_or(text));
        } else {
            joined.push_str(text.strip_prefix("  ").unwrap_or(text));
        }
        joined.push(' ');
    }
    joined.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn codex_error_hides_reset_credits_and_wraps_at_sixty_columns() {
    let message = "the provider credential was rejected before any usage window \
could be read from the remote service for this workspace";
    let entries = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: message.to_owned(),
        },
    }];
    let lines = rendered_detail_lines(&entries);
    let texts: Vec<String> = lines.iter().map(ToString::to_string).collect();
    let joined = texts.join("\n");
    assert!(!joined.contains("Reset Credits"), "{joined}");
    assert!(!joined.contains(BANKED_RESET_BUTTON), "{joined}");
    assert!(!joined.contains("expires"), "{joined}");

    let error_texts = codex_error_slice(&lines);
    assert!(error_texts.len() >= 2, "{error_texts:?}");
    assert!(error_texts[0].starts_with("  error: "), "{error_texts:?}");
    for continuation in &error_texts[1..] {
        assert!(continuation.starts_with("  "), "{continuation}");
        assert!(!continuation.contains("error:"), "{continuation}");
    }
    for text in &error_texts {
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= CODEX_ERROR_LINE_MAX_WIDTH,
            "{text}"
        );
    }
    assert_eq!(
        normalized_words(&error_texts, "  error: "),
        message.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    assert_error_styling(&lines, &error_texts);

    let short = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "boom".to_owned(),
        },
    }];
    let short_lines = rendered_detail_lines(&short);
    let short_texts: Vec<String> = short_lines.iter().map(ToString::to_string).collect();
    assert_eq!(error_row_texts(&short_lines), ["  error: boom"]);
    assert!(short_texts.iter().any(|text| text == "  error: boom"));
}

#[test]
fn codex_stale_keeps_sample_and_windows_but_hides_reset_credits() {
    let message = "the refresh timed out before the provider answered any of the \
usage questions sent to the remote limits service today";
    let status = codex_usage_status_with_reset_credit_expiry(
        12.0,
        34.0,
        None,
        None,
        false,
        Some(2),
        vec![4_102_444_800],
    );
    let HarnessLimitStatus::CodexUsage(details, at) = status else {
        unreachable!()
    };
    let entries = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Stale(details, at, message.to_owned()),
    }];
    let lines = rendered_detail_lines(&entries);
    let texts: Vec<String> = lines.iter().map(ToString::to_string).collect();
    let joined = texts.join("\n");
    assert!(joined.contains("stale: sampled"), "{joined}");
    assert!(joined.contains("5h"), "{joined}");
    assert!(joined.contains("weekly"), "{joined}");
    assert!(!joined.contains("Reset Credits"), "{joined}");
    assert!(!joined.contains(BANKED_RESET_BUTTON), "{joined}");
    assert!(!joined.contains("expires"), "{joined}");

    let error_texts = codex_error_slice(&lines);
    assert!(error_texts.len() >= 2, "{error_texts:?}");
    for text in &error_texts {
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= CODEX_ERROR_LINE_MAX_WIDTH,
            "{text}"
        );
    }
    assert_eq!(
        normalized_words(&error_texts, "  error: "),
        message.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    assert_error_styling(&lines, &error_texts);
}

#[test]
fn codex_error_wrapping_handles_long_tokens_newlines_and_wide_chars() {
    let token = "x".repeat(70);
    let entries = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: token.clone(),
        },
    }];
    let lines = rendered_detail_lines(&entries);
    let error_texts = codex_error_slice(&lines);
    assert!(error_texts.len() >= 2, "{error_texts:?}");
    for text in &error_texts {
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= CODEX_ERROR_LINE_MAX_WIDTH,
            "{text}"
        );
    }
    let joined: String = error_texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            if index == 0 {
                text.strip_prefix("  error: ")
                    .or_else(|| text.strip_prefix("  error:"))
                    .unwrap_or(text)
            } else {
                text.strip_prefix("  ").unwrap_or(text)
            }
        })
        .collect();
    assert_eq!(joined, token);
    assert_error_styling(&lines, &error_texts);

    let entries = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "first failure line\nsecond failure line continues here".to_owned(),
        },
    }];
    let lines = rendered_detail_lines(&entries);
    let error_texts = codex_error_slice(&lines);
    assert!(
        error_texts
            .iter()
            .any(|text| text == "  error: first failure line"),
        "{error_texts:?}"
    );
    assert!(
        error_texts
            .iter()
            .any(|text| text == "  second failure line continues here"),
        "{error_texts:?}"
    );
    for text in &error_texts {
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= CODEX_ERROR_LINE_MAX_WIDTH,
            "{text}"
        );
    }
    assert_error_styling(&lines, &error_texts);

    let wide = "日本語".repeat(20);
    let entries = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: wide.clone(),
        },
    }];
    let lines = rendered_detail_lines(&entries);
    let error_texts = codex_error_slice(&lines);
    assert!(error_texts.len() >= 2, "{error_texts:?}");
    for text in &error_texts {
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= CODEX_ERROR_LINE_MAX_WIDTH,
            "{text}"
        );
    }
    let joined: String = error_texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            if index == 0 {
                text.strip_prefix("  error: ")
                    .or_else(|| text.strip_prefix("  error:"))
                    .unwrap_or(text)
            } else {
                text.strip_prefix("  ").unwrap_or(text)
            }
        })
        .collect();
    assert_eq!(joined, wide);
    assert_error_styling(&lines, &error_texts);
}

#[test]
fn non_codex_error_stays_single_unwrapped_row_and_normal_codex_keeps_reset_credits() {
    let message = "credential lookup failed while reading the local account \
configuration file for this workspace";
    let entries = [HarnessLimitEntry {
        harness: HarnessKind::Antigravity,
        status: HarnessLimitStatus::Error {
            message: message.to_owned(),
        },
    }];
    let lines = rendered_detail_lines(&entries);
    let texts: Vec<String> = lines.iter().map(ToString::to_string).collect();
    let error_texts: Vec<&String> = texts
        .iter()
        .filter(|text| text.contains("error:"))
        .collect();
    assert_eq!(error_texts.len(), 1, "{texts:?}");
    assert_eq!(error_texts[0].as_str(), format!("  error: {message}"));

    let normal = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status_with_reset_credit_expiry(
            12.0,
            34.0,
            None,
            None,
            false,
            Some(2),
            vec![4_102_444_800],
        ),
    }];
    let normal_lines = harness_limits_detail_lines_at(&normal, false, None, None, 1_700_000_000);
    assert!(
        normal_lines
            .iter()
            .any(|line| line == "Reset Credits  [ Use banked reset ]"),
        "{normal_lines:?}"
    );
    assert!(
        normal_lines
            .iter()
            .any(|line| line.starts_with("  expires ")),
        "{normal_lines:?}"
    );

    let limits = parse_codex_rate_limit_payload(&json!({
        "rateLimits": {"secondary": {"windowDurationMins": 10080, "usedPercent": 34}},
        "rateLimitResetCredits": {"availableCount": 0},
    }))
    .unwrap();
    let empty = [HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::CodexUsage(limits, 1_700_000_000),
    }];
    let empty_lines = harness_limits_detail_lines_at(&empty, false, None, None, 1_700_000_000);
    assert!(
        empty_lines.iter().any(|line| line == "No Reset Credits"),
        "{empty_lines:?}"
    );
}

#[test]
fn codex_overview_rows_hide_reset_credits_on_error() {
    let (_temp, root) = temp_root();
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    let has_reset_row = |rows: &[HarnessLimitsDetailRow]| {
        rows.iter()
            .any(|row| matches!(row, HarnessLimitsDetailRow::ResetCredits { .. }))
    };
    let has_expiry_row = |rows: &[HarnessLimitsDetailRow]| {
        rows.iter().any(|row| match row {
            HarnessLimitsDetailRow::Text(text) => text.contains("expires"),
            HarnessLimitsDetailRow::Styled(segments) => {
                segments.iter().any(|(text, _)| text.contains("expires"))
            }
            HarnessLimitsDetailRow::ResetCredits { .. } => false,
        })
    };

    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "offline while reading the remote usage windows for this \
workspace account today"
                .to_owned(),
        },
    }];
    let rows = app.codex_overview_rows(false, 1_700_000_000);
    assert!(!has_reset_row(&rows));
    assert!(!has_expiry_row(&rows));

    let status = codex_usage_status_with_reset_credit_expiry(
        12.0,
        34.0,
        None,
        None,
        false,
        Some(2),
        vec![4_102_444_800],
    );
    let HarnessLimitStatus::CodexUsage(details, at) = status else {
        unreachable!()
    };
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Stale(details, at, "offline".to_owned()),
    }];
    let rows = app.codex_overview_rows(false, 1_700_000_000);
    assert!(!has_reset_row(&rows));
    assert!(!has_expiry_row(&rows));

    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(12.0, 34.0, None, None, false),
    }];
    let rows = app.codex_overview_rows(false, 1_700_000_000);
    assert!(has_reset_row(&rows));

    app.harness_limits = Vec::new();
    let rows = app.codex_overview_rows(false, 1_700_000_000);
    assert!(has_reset_row(&rows));
}

#[test]
fn codex_limits_view_refreshes_stale_failed_and_expired_limits_and_renders_refreshing() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root);
    app.harness_limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::Error {
            message: "temporary failure".to_owned(),
        },
    }];

    app.open_limits_view(Rect::new(2, 14, 18, 1), LimitsView::Codex);
    let overlay = app.harness_limits_overlay.as_ref().expect("codex overlay");
    assert_eq!(overlay.view, LimitsView::Codex);
    assert!(overlay.codex_read_due);

    // While `codex_read_due` is set, `LimitsView::Codex` renders the refreshing state.
    let rendering = render_to_text(&mut app, 100, 28);
    assert!(
        rendering.contains("Refreshing") || rendering.contains("refreshing"),
        "{rendering}"
    );

    // Completing a HarnessLimits refresh clears `codex_read_due` when fresh entries arrive.
    let generation = app.begin_harness_limits_refresh();
    let _ = app_tx;
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        generation,
        HarnessLimitsRefresh {
            entries: Some(vec![HarnessLimitEntry {
                harness: HarnessKind::Codex,
                status: codex_usage_status(15.0, 20.0, None, None, false),
            }]),
            warning: None,
        },
    )));
    assert!(
        !app.harness_limits_overlay
            .as_ref()
            .expect("codex overlay")
            .codex_read_due
    );
}
