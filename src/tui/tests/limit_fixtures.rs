use super::*;

pub(super) fn codex_usage_status(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
) -> HarnessLimitStatus {
    codex_usage_status_with_reset_credits(
        five_hour_used_percent,
        weekly_used_percent,
        five_hour_resets_at_epoch_secs,
        weekly_resets_at_epoch_secs,
        rate_limit_reached,
        None,
    )
}

pub(super) fn codex_usage_status_with_reset_credits(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_and_reset_credits(
        vec![
            ProviderRateLimitWindow {
                duration_mins: CODEX_FIVE_HOUR_WINDOW_MINS,
                used_percent: five_hour_used_percent,
                resets_at_epoch_secs: five_hour_resets_at_epoch_secs,
            },
            ProviderRateLimitWindow {
                duration_mins: CODEX_WEEKLY_WINDOW_MINS,
                used_percent: weekly_used_percent,
                resets_at_epoch_secs: weekly_resets_at_epoch_secs,
            },
        ],
        rate_limit_reached,
        reset_credits_available,
    )
}

pub(super) fn codex_usage_status_with_reset_credit_expiry(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
    reset_credit_expiries_at_epoch_secs: Vec<i64>,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_reset_credits_and_expiry(
        vec![
            ProviderRateLimitWindow {
                duration_mins: CODEX_FIVE_HOUR_WINDOW_MINS,
                used_percent: five_hour_used_percent,
                resets_at_epoch_secs: five_hour_resets_at_epoch_secs,
            },
            ProviderRateLimitWindow {
                duration_mins: CODEX_WEEKLY_WINDOW_MINS,
                used_percent: weekly_used_percent,
                resets_at_epoch_secs: weekly_resets_at_epoch_secs,
            },
        ],
        rate_limit_reached,
        reset_credits_available,
        reset_credit_expiries_at_epoch_secs,
    )
}

pub(super) fn codex_usage_status_with_windows(
    windows: Vec<ProviderRateLimitWindow>,
    rate_limit_reached: bool,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_and_reset_credits(windows, rate_limit_reached, None)
}

pub(super) fn codex_usage_status_with_windows_and_reset_credits(
    windows: Vec<ProviderRateLimitWindow>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
) -> HarnessLimitStatus {
    codex_usage_status_with_windows_reset_credits_and_expiry(
        windows,
        rate_limit_reached,
        reset_credits_available,
        Vec::new(),
    )
}

pub(super) fn codex_usage_status_with_windows_reset_credits_and_expiry(
    windows: Vec<ProviderRateLimitWindow>,
    rate_limit_reached: bool,
    reset_credits_available: Option<u64>,
    reset_credit_expiries_at_epoch_secs: Vec<i64>,
) -> HarnessLimitStatus {
    HarnessLimitStatus::CodexUsage(
        ProviderRateLimitDetails {
            provider: HarnessKind::Codex,
            explicit_reached: rate_limit_reached,
            reset_credits: crate::rate_limits::CodexResetCredits::from_payload(&json!({
                "availableCount": reset_credits_available,
                "credits": (!reset_credit_expiries_at_epoch_secs.is_empty()).then(|| reset_credit_expiries_at_epoch_secs.iter().map(|at| json!({"expiresAt": at})).collect::<Vec<_>>())
            })),
            windows,
        },
        1_700_000_000,
    )
}

pub(super) fn expected_reset_credit_expiry_date_text(expires_at_epoch_secs: i64) -> String {
    let utc_time = OffsetDateTime::from_unix_timestamp(expires_at_epoch_secs).unwrap();
    let display_time = time::UtcOffset::current_local_offset()
        .map(|offset| utc_time.to_offset(offset))
        .unwrap_or(utc_time);
    format!(
        "{} {}, {}",
        short_month_name(display_time.month()),
        display_time.day(),
        display_time.year()
    )
}

pub(super) fn short_month_name(month: time::Month) -> &'static str {
    match month {
        time::Month::January => "Jan",
        time::Month::February => "Feb",
        time::Month::March => "Mar",
        time::Month::April => "Apr",
        time::Month::May => "May",
        time::Month::June => "Jun",
        time::Month::July => "Jul",
        time::Month::August => "Aug",
        time::Month::September => "Sep",
        time::Month::October => "Oct",
        time::Month::November => "Nov",
        time::Month::December => "Dec",
    }
}

pub(super) fn harness_limit_entry_with_reset_credit_expiries(count: usize) -> HarnessLimitEntry {
    let first_expiry = time::macros::datetime!(2026-07-17 12:00 UTC).unix_timestamp();
    let expiries = (0..count)
        .map(|index| first_expiry + i64::try_from(index).unwrap() * 24 * 60 * 60)
        .collect::<Vec<_>>();
    HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status_with_reset_credit_expiry(
            12.0,
            34.0,
            None,
            None,
            false,
            Some(u64::try_from(count).unwrap()),
            expiries,
        ),
    }
}

pub(super) fn open_harness_limits_overlay_for_test(app: &mut TuiApp, width: u16, height: u16) {
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::HarnessLimits];
    render_to_text(app, width, height);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::HarnessLimits)
        .copied()
        .expect("harness limits footer hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    render_to_text(app, width, height);
}

pub(super) fn assert_admission_pending(active: &ActiveTask) {
    // No worker has had a chance to emit Started on this current-thread runtime.
    assert_eq!(
        active.phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert!(active.live_answer_sender.is_some());
}

pub(super) fn running_limit_task(root: &Utf8Path, now: OffsetDateTime) -> RecentTask {
    let mut task = completed_priced_limit_history_task(root, "wf", now, 10);
    task.metadata.status = TaskStatus::Running;
    let step = &mut task.metadata.steps[0];
    step.status = StepStatus::Running;
    step.completed_at = None;
    let call = step.latest_harness_invocation.as_mut().unwrap();
    call.started_at = now;
    call.completed_at = None;
    call.status = HarnessInvocationStatus::Running;
    task
}

pub(super) fn update_limit_task(task: &mut RecentTask, at: OffsetDateTime, tokens: u64) {
    task.metadata.updated_at = at;
    let step = &mut task.metadata.steps[0];
    step.usage.tokens_read = tokens;
    step.latest_harness_invocation.as_mut().unwrap().usage = step.usage;
}

pub(super) fn publish_limit_dashboard(app: &mut TuiApp, tasks: Vec<RecentTask>) {
    let generation = app.task_dashboard_projection.begin_refresh().unwrap();
    app.handle_projection_message(
        TuiProjectionMessage::TaskDashboard {
            generation,
            result: Ok(Box::new(TaskDashboardSnapshot {
                tasks,
                ..Default::default()
            })),
        },
        None,
    );
}

pub(super) fn check_delayed_limit_update(completed: bool) {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let now = OffsetDateTime::now_utc();
    let before = now - time::Duration::minutes(2);
    let reading = now - time::Duration::MINUTE;
    let mut task = running_limit_task(&root, before);
    app.recent_tasks = vec![task.clone()];
    app.harness_limits = vec![codex_available_limit_entry(80.0, 80.0, None, None)];
    app.observe_usage_limits(before);
    update_limit_task(&mut task, reading, 12_000_000);
    app.recent_tasks = vec![task.clone()];
    app.runtime_tx = Some(test_channels().0);
    let key = insert_scheduler_task(
        &mut app,
        &task,
        super::super::scheduler::ActiveTaskPhase::Running,
    );
    app.harness_limits = vec![codex_available_limit_entry(82.0, 82.0, None, None)];
    app.observe_usage_limits(reading);
    assert_eq!(app.pending_limit_observations.len(), 2);
    update_limit_task(&mut task, now, 14_000_000);
    if completed {
        task.metadata.status = TaskStatus::Completed;
        let step = &mut task.metadata.steps[0];
        step.status = StepStatus::Completed;
        step.completed_at = Some(now);
        let call = step.latest_harness_invocation.as_mut().unwrap();
        call.status = HarnessInvocationStatus::Completed;
        call.completed_at = Some(now);
    }
    publish_limit_dashboard(&mut app, vec![task]);
    assert_eq!(
        app.chart_limit_allowances(now),
        Some([Some(175.0), Some(175.0)])
    );
    for window in &app.current_limit_estimates([], now)[0].windows {
        assert_eq!(window.remaining_usd, 28.0);
    }
    app.active_tasks.remove(&key);
    app.harness_limits = vec![codex_available_limit_entry(84.0, 84.0, None, None)];
    app.observe_usage_limits(now);
    for window in &app.current_limit_estimates([], now)[0].windows {
        assert_eq!(window.full_limit_usd, 175.0);
        assert_eq!(window.remaining_usd, 28.0);
    }
}
