use super::*;

#[test]
fn codex_rate_limit_parser_uses_current_fields_for_display_and_forecast() {
    let payload = serde_json::json!({
        "result": {
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": { "windowDurationMins": 300, "usedPercent": 12 },
                    "secondary": { "windowDurationMins": 10080, "usedPercent": 44 },
                    "rateLimitReachedType": "primary"
                }
            },
            "rateLimitResetCredits": {
                "availableCount": 2
            }
        }
    });

    let limits = parse_codex_rate_limit_payload(&payload).unwrap();

    assert_eq!(limits.windows.len(), 2);
    assert_eq!(limits.codex_five_hour_window().unwrap().used_percent, 12.0);
    assert_eq!(limits.codex_weekly_window().unwrap().used_percent, 44.0);
    assert!(limits.explicit_reached);
    assert_eq!(limits.reset_credits.available_count(), Some(2));

    let entry = HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: HarnessLimitStatus::CodexUsage(limits, 1_700_000_000),
    };
    let detail_text =
        harness_limits_detail_lines_at(std::slice::from_ref(&entry), false, None, None, 0)
            .join("\n");
    assert!(detail_text.contains("  5h       0% left"));
    assert!(detail_text.contains("  weekly   0% left"));
    assert!(detail_text.contains("Reset Credits  [ Use banked reset ]"));
    assert_eq!(
        harness_limits_footer(&[entry], false).unwrap(),
        ("Codex 5h 0% wk 0%".to_owned(), FooterTone::Error)
    );
}

#[test]
fn codex_rate_limit_forecast_skips_missing_windows() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(10);
    let history = (0..5)
        .map(|_| {
            completed_priced_limit_history_task(
                &root,
                "partial-limit",
                now - time::Duration::hours(1),
                1,
            )
        })
        .collect::<Vec<_>>();
    let limits = vec![HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status_with_windows(
            vec![ProviderRateLimitWindow {
                duration_mins: CODEX_WEEKLY_WINDOW_MINS,
                used_percent: 25.0,
                resets_at_epoch_secs: Some((now + time::Duration::hours(1)).unix_timestamp()),
            }],
            false,
        ),
    }];

    let (_, estimates) = measured_limits(&limit_task_metadata(&history, []), &[], &limits, now);

    assert_eq!(estimates.len(), 1);
    assert_eq!(estimates[0].windows.len(), 1);
    assert_eq!(estimates[0].windows[0].kind, LimitWindowKind::Weekly);
}

#[test]
fn charts_skip_subtask_group_parent_metrics_but_keep_child_tasks() {
    let (_temp, root) = temp_root();
    let (mut parent, _first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Completed,
        TaskStatus::Completed,
        TaskStatus::Completed,
    );
    parent.metadata.steps = vec![dashboard_priced_step(
        "parent",
        Some(HarnessKind::Codex),
        "gpt-5",
        StepUsageMetrics {
            tokens_read: 9_000,
            ..StepUsageMetrics::default()
        },
    )];
    second.metadata.steps = vec![dashboard_priced_step(
        "child",
        Some(HarnessKind::Codex),
        "gpt-5",
        StepUsageMetrics {
            tokens_read: 300,
            tokens_written: 20,
            ..StepUsageMetrics::default()
        },
    )];

    let aggregate = aggregate_charts_for_test(
        &[parent, second.clone()],
        &ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        },
        OffsetDateTime::now_utc(),
    );

    assert_eq!(aggregate.tasks.len(), 1);
    assert_eq!(aggregate.tasks[0].task_id, second.metadata.id);
    assert_eq!(aggregate.totals.usage.tokens_read, 300);
    assert_eq!(aggregate.totals.usage.tokens_written, 20);
}
