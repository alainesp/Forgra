use super::*;

fn check_key(provider: HarnessKind, kind: ProviderCheckKind) -> ProviderCheckKey {
    ProviderCheckKey::new(provider, kind)
}

fn record_ok(app: &mut TuiApp, provider: HarnessKind, kind: ProviderCheckKind) {
    app.record_provider_check(provider, kind, CheckOutcome::Success);
}

fn record_fail(app: &mut TuiApp, provider: HarnessKind, kind: ProviderCheckKind, detail: &str) {
    app.record_provider_check(provider, kind, CheckOutcome::failure(detail));
}

fn is_visible(app: &TuiApp, provider: HarnessKind, kind: ProviderCheckKind) -> bool {
    app.provider_health.is_visible(check_key(provider, kind))
}

fn has_notice(app: &TuiApp, provider: HarnessKind, kind: ProviderCheckKind) -> bool {
    app.notifications
        .has_availability_notice(check_key(provider, kind))
}

fn health_app(root: Utf8PathBuf) -> TuiApp {
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    app.open_core_tab(MainView::Dashboard);
    app.focus_pane = FocusPane::Main;
    clear_panel_warnings(&mut app);
    app
}

fn install_health_writer(app: &mut TuiApp) {
    let state_dir = app.state_dir.clone();
    app.writer = Some(WorkspaceWriter::start(state_dir));
}

fn refresh(app: &mut TuiApp, message: TuiRefreshMessage) {
    app.handle_tui_message(TuiMessage::Refresh(message));
}

fn send_catalog(
    app: &mut TuiApp,
    outcomes: Vec<crate::harness_catalog::ModelDiscoveryOutcome>,
    warnings: Vec<String>,
    local_warnings: Vec<String>,
) {
    let catalog = app.model_catalog.clone();
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
        CatalogRefresh {
            muse: None,
            fresh: Vec::new(),
            catalog,
            warnings,
            outcomes,
            local_warnings,
        },
    )));
}

fn discovery_ok(provider: HarnessKind) -> crate::harness_catalog::ModelDiscoveryOutcome {
    crate::harness_catalog::ModelDiscoveryOutcome {
        harness: provider,
        status: crate::harness_catalog::ModelDiscoveryStatus::Success,
    }
}

fn discovery_fail(
    provider: HarnessKind,
    detail: &str,
) -> crate::harness_catalog::ModelDiscoveryOutcome {
    crate::harness_catalog::ModelDiscoveryOutcome {
        harness: provider,
        status: crate::harness_catalog::ModelDiscoveryStatus::Failure(detail.to_owned()),
    }
}

fn close_warnings(app: &mut TuiApp) {
    let _ = render_to_buffer(app, 160, 34);
    let close = main_hit(app, |kind| matches!(kind, MainContentHitKind::WarningClose));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
}

#[test]
fn first_success_and_repeated_success_are_quiet() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 140, 24);
    assert!(!text.contains("Notice -"), "{text}");
    assert!(!text.contains("stopped working"), "{text}");
}

#[test]
fn failure_before_first_success_stays_quiet_then_announces_available() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_fail(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery,
        "missing",
    );
    record_fail(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery,
        "missing again",
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(
        app.footer_message()
            .is_none_or(|(text, _)| !text.contains("Model discovery"))
    );
    record_ok(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery,
    );
    assert!(has_notice(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(text.contains("model discovery available"), "{text}");
    assert!(
        text.contains("Model discovery is now available for Claude Code"),
        "{text}"
    );
}

#[test]
fn worked_then_failed_warns_and_recovery_announces_recovered() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "timed out",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Model discovery stopped working for Codex"),
        "{text}"
    );
    assert!(text.contains("timed out"), "{text}");
    assert!(
        app.footer_message()
            .is_some_and(|(text, _)| text.contains("Model discovery stopped working for Codex"))
    );
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(!text.contains("stopped working"), "{text}");
    assert!(text.contains("model discovery recovered"), "{text}");
    assert!(text.contains("has recovered"), "{text}");
}

#[test]
fn dismissed_warning_stays_dismissed_until_success_then_warns_again() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(
        &mut app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery,
        "boom one",
    );
    close_warnings(&mut app);
    assert!(!is_visible(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery
    ));
    record_fail(
        &mut app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery,
        "boom two",
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(!text.contains("stopped working"), "{text}");
    assert!(
        app.footer_message()
            .is_none_or(|(text, _)| !text.contains("stopped working"))
    );
    // The newer failure still updates the stored diagnostic detail.
    let record = app
        .provider_health
        .document
        .checks
        .get(&check_key(
            HarnessKind::Muse,
            ProviderCheckKind::ModelDiscovery,
        ))
        .unwrap();
    assert_eq!(record.detail.as_deref(), Some("boom two"));
    record_ok(
        &mut app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery,
    );
    assert!(has_notice(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery
    ));
    record_fail(
        &mut app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery,
        "boom three",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Model discovery stopped working for Muse Code"),
        "{text}"
    );
    assert!(text.contains("boom three"), "{text}");
}

#[test]
fn skipped_outcomes_change_nothing() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    app.record_provider_check(
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        CheckOutcome::NoObservation,
    );
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    app.record_provider_check(
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        CheckOutcome::NoObservation,
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    let record = app
        .provider_health
        .document
        .checks
        .get(&check_key(HarnessKind::Codex, ProviderCheckKind::Usage))
        .unwrap();
    assert_eq!(record.last_succeeded, Some(true));
}

#[test]
fn model_and_usage_histories_are_independent() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "no models",
    );
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "no usage",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    assert!(has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Model discovery stopped working for Codex"),
        "{text}"
    );
    assert!(
        text.contains("Usage check is now available for Codex"),
        "{text}"
    );
}

#[test]
fn fake_variant_normalizes_to_real_provider_key() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(&mut app, HarnessKind::FakeCodex, ProviderCheckKind::Usage);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down",
    );
    assert!(is_visible(
        &app,
        HarnessKind::FakeCodex,
        ProviderCheckKind::Usage
    ));
    assert_eq!(app.provider_health.document.checks.len(), 1);
}

#[test]
fn catalog_outcomes_drive_health_and_local_warnings_stay_ordinary() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    send_catalog(
        &mut app,
        vec![discovery_ok(HarnessKind::Codex)],
        vec!["TUI model catalog cache save failed: disk".to_owned()],
        vec!["TUI model catalog cache save failed: disk".to_owned()],
    );
    // A successful response counts even though saving failed locally.
    let text = render_to_text(&mut app, 160, 24);
    assert!(text.contains("cache save failed"), "{text}");
    assert!(!text.contains("stopped working"), "{text}");
    send_catalog(
        &mut app,
        vec![discovery_fail(HarnessKind::Codex, "empty model list")],
        vec!["Codex model discovery failed. Retaining previous choices. empty".to_owned()],
        Vec::new(),
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(
        app.model_catalog_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("Retaining previous choices"))
    );
    // A local-only refresh does not change check history.
    send_catalog(
        &mut app,
        Vec::new(),
        vec!["launch settings invalid".to_owned()],
        vec!["launch settings invalid".to_owned()],
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
}

#[test]
fn catalog_local_only_refresh_does_not_record_a_failure() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    send_catalog(
        &mut app,
        Vec::new(),
        vec!["TUI model catalog cache lock failed: busy".to_owned()],
        vec!["TUI model catalog cache lock failed: busy".to_owned()],
    );
    send_catalog(
        &mut app,
        vec![discovery_ok(HarnessKind::Codex)],
        Vec::new(),
        Vec::new(),
    );
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
}

#[test]
fn claude_usage_empty_response_succeeds_and_failure_warns_after_success() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    let generation = app.claude_limits.begin_for_test();
    refresh(&mut app, TuiRefreshMessage::ClaudeLimits(generation, None));
    assert!(!is_visible(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::Usage
    ));
    let generation = app.claude_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::ClaudeLimits(generation, Some(Vec::new())),
    );
    assert!(has_notice(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::Usage
    ));
    let generation = app.claude_limits.begin_for_test();
    refresh(&mut app, TuiRefreshMessage::ClaudeLimits(generation, None));
    assert!(is_visible(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::Usage
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Claude Code usage check is unavailable"),
        "{text}"
    );
    // Detailed diagnostics keep the stale wording.
    assert!(
        app.claude_limits
            .rows(OffsetDateTime::now_utc().unix_timestamp())
            .iter()
            .any(|row| matches!(row, HarnessLimitsDetailRow::Text(text) if text.contains("stale")))
    );
}

#[test]
fn muse_usage_no_usage_succeeds_and_unavailable_fails() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    let generation = app.muse_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::MuseLimits(generation, crate::muse::usage::UsageOutcome::Unavailable),
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::Usage
    ));
    let generation = app.muse_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::MuseLimits(generation, crate::muse::usage::UsageOutcome::NoUsage),
    );
    assert!(has_notice(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::Usage
    ));
    let now = crate::muse::usage::now();
    let reading = crate::muse::usage::Allowance::fixture(
        Some("Pro"),
        now,
        Some((25.0, now + 3_600_000)),
        Some((42.0, now + 86_400_000)),
    );
    let generation = app.muse_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::MuseLimits(
            generation,
            crate::muse::usage::UsageOutcome::Reading(reading),
        ),
    );
    let generation = app.muse_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::MuseLimits(generation, crate::muse::usage::UsageOutcome::Unavailable),
    );
    assert!(is_visible(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::Usage
    ));
}

#[test]
fn obsolete_usage_results_do_not_record() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    let generation = app.claude_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::ClaudeLimits(generation + 99, None),
    );
    assert!(
        !app.provider_health
            .document
            .checks
            .contains_key(&check_key(HarnessKind::Claude, ProviderCheckKind::Usage))
    );
    let generation = app.muse_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::MuseLimits(
            generation + 99,
            crate::muse::usage::UsageOutcome::Unavailable,
        ),
    );
    assert!(
        !app.provider_health
            .document
            .checks
            .contains_key(&check_key(HarnessKind::Muse, ProviderCheckKind::Usage))
    );
}

#[test]
fn copilot_and_antigravity_usage_handlers_record_outcomes() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    let generation = app.copilot_limits.begin_for_test();
    refresh(&mut app, TuiRefreshMessage::CopilotLimits(generation, None));
    assert!(!is_visible(
        &app,
        HarnessKind::Copilot,
        ProviderCheckKind::Usage
    ));
    let generation = app.copilot_limits.begin_for_test();
    refresh(
        &mut app,
        TuiRefreshMessage::CopilotLimits(generation, Some("AI credits used 2 / 10".to_owned())),
    );
    assert!(has_notice(
        &app,
        HarnessKind::Copilot,
        ProviderCheckKind::Usage
    ));

    refresh(
        &mut app,
        TuiRefreshMessage::AntigravityLimits(Err("sign-in expired".to_owned())),
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Antigravity,
        ProviderCheckKind::Usage
    ));
    refresh(
        &mut app,
        TuiRefreshMessage::AntigravityLimits(Ok(crate::antigravity_limits::Snapshot::default())),
    );
    assert!(has_notice(
        &app,
        HarnessKind::Antigravity,
        ProviderCheckKind::Usage
    ));
}

#[test]
fn opencode_usage_unsupported_is_no_observation_and_empty_is_success() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    let generation = app.opencode_limits.begin_refresh(Instant::now());
    refresh(
        &mut app,
        TuiRefreshMessage::OpenCodeLimits(
            generation,
            Ok(crate::opencode_limits::LimitsOutcome::Unsupported),
        ),
    );
    assert!(
        !app.provider_health
            .document
            .checks
            .contains_key(&check_key(HarnessKind::OpenCode, ProviderCheckKind::Usage))
    );
    let generation = app.opencode_limits.begin_refresh(Instant::now());
    refresh(
        &mut app,
        TuiRefreshMessage::OpenCodeLimits(
            generation,
            Ok(crate::opencode_limits::LimitsOutcome::NoLimits),
        ),
    );
    assert!(!has_notice(
        &app,
        HarnessKind::OpenCode,
        ProviderCheckKind::Usage
    ));
    let generation = app.opencode_limits.begin_refresh(Instant::now());
    refresh(
        &mut app,
        TuiRefreshMessage::OpenCodeLimits(generation, Err("upstream exploded".to_owned())),
    );
    assert!(is_visible(
        &app,
        HarnessKind::OpenCode,
        ProviderCheckKind::Usage
    ));
    let generation = app.opencode_limits.begin_refresh(Instant::now());
    refresh(
        &mut app,
        TuiRefreshMessage::OpenCodeLimits(
            generation,
            Ok(crate::opencode_limits::LimitsOutcome::Limits(
                crate::opencode_limits::Snapshot::default(),
            )),
        ),
    );
    assert!(has_notice(
        &app,
        HarnessKind::OpenCode,
        ProviderCheckKind::Usage
    ));
    assert!(!is_visible(
        &app,
        HarnessKind::OpenCode,
        ProviderCheckKind::Usage
    ));
}

#[test]
fn codex_usage_handler_records_and_keeps_detailed_diagnostic() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    let send = |app: &mut TuiApp, status: HarnessLimitStatus| {
        let generation = app.harness_limits_generation;
        refresh(
            app,
            TuiRefreshMessage::HarnessLimits(
                generation,
                HarnessLimitsRefresh {
                    entries: Some(vec![HarnessLimitEntry {
                        harness: HarnessKind::Codex,
                        status,
                    }]),
                    warning: None,
                },
            ),
        );
    };
    send(
        &mut app,
        HarnessLimitStatus::Error {
            message: "provider failed".to_owned(),
        },
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    assert!(
        app.codex_limits_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("provider failed"))
    );
    assert!(
        app.footer_message()
            .is_none_or(|(text, _)| !text.contains("provider failed"))
    );
    send(
        &mut app,
        codex_available_limit_entry(10.0, 20.0, None, None).status,
    );
    assert!(has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    send(
        &mut app,
        HarnessLimitStatus::Error {
            message: "provider failed again".to_owned(),
        },
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(text.contains("Codex usage check is unavailable"), "{text}");
    // The failed refresh retains the stale sample in detailed diagnostics.
    assert!(
        app.harness_limits
            .iter()
            .any(|entry| matches!(entry.status, HarnessLimitStatus::Stale(..)))
    );
}

#[test]
fn evidence_import_seeds_only_proven_successes() {
    let (_temp, root) = temp_root();
    let mut catalog = HarnessCatalog::with_static_fallbacks();
    let discovered = |value: &str| HarnessCatalogEntry {
        models: vec![HarnessModel::plain(value)],
        ..Default::default()
    };
    let mut codex = discovered("gpt-real");
    codex.generation = Some(7);
    catalog.harnesses.insert(HarnessKind::Codex, codex);
    let mut muse = discovered("ember-real");
    muse.generation = Some(9);
    catalog.harnesses.insert(HarnessKind::Muse, muse);
    // ACP-session learning and manual choices carry models but no generation.
    let mut opencode = discovered("vendor/model");
    opencode.opencode_agents = vec!["build".to_owned()];
    catalog.harnesses.insert(HarnessKind::OpenCode, opencode);
    catalog
        .harnesses
        .insert(HarnessKind::Claude, discovered("claude-manual"));
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    let notifications_path = super::super::notifications::path(&root);
    fs::create_dir_all(notifications_path.parent().unwrap()).unwrap();
    fs::write(
        &notifications_path,
        r#"{"version":1,"models":{},"limits":{"antigravity":{"weekly":{"at":100,"remaining":50.0,"reset":200}},"codex":{"Weekly":{"at":100,"remaining":150.0,"reset":null}},"opencode":{"Go weekly":{"at":100,"remaining":10.0,"reset":null}}},"pending":[]}"#,
    )
    .unwrap();

    let mut app = health_app(root.clone());
    let seeded = |app: &TuiApp, provider: HarnessKind, kind: ProviderCheckKind| {
        app.provider_health
            .document
            .checks
            .get(&check_key(provider, kind))
            .is_some_and(|record| record.ever_succeeded && record.last_succeeded == Some(true))
    };
    assert!(seeded(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(seeded(
        &app,
        HarnessKind::Muse,
        ProviderCheckKind::ModelDiscovery
    ));
    // Static Antigravity fallbacks do not count.
    assert!(!seeded(
        &app,
        HarnessKind::Antigravity,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(!seeded(
        &app,
        HarnessKind::OpenCode,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(!seeded(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(seeded(
        &app,
        HarnessKind::Antigravity,
        ProviderCheckKind::Usage
    ));
    assert!(seeded(
        &app,
        HarnessKind::OpenCode,
        ProviderCheckKind::Usage
    ));
    // The invalid Codex reading does not count.
    assert!(!seeded(&app, HarnessKind::Codex, ProviderCheckKind::Usage));
    assert!(!seeded(&app, HarnessKind::Muse, ProviderCheckKind::Usage));

    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "gone",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    record_fail(
        &mut app,
        HarnessKind::Antigravity,
        ProviderCheckKind::ModelDiscovery,
        "gone",
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Antigravity,
        ProviderCheckKind::ModelDiscovery
    ));
}

#[test]
fn evidence_import_counts_saved_codex_usage_estimates() {
    let (_temp, root) = temp_root();
    let snapshot = cached_codex_limit_snapshot(OffsetDateTime::now_utc(), None);
    save_usage_limit_estimate_snapshot(&root, &snapshot).unwrap();
    let app = health_app(root);
    assert!(
        app.provider_health
            .document
            .checks
            .get(&check_key(HarnessKind::Codex, ProviderCheckKind::Usage))
            .is_some_and(|record| record.ever_succeeded)
    );
}

#[test]
fn open_warning_stays_hidden_after_restart_until_fresh_failure() {
    let (_temp, root) = temp_root();
    {
        let mut app = health_app(root.clone());
        install_health_writer(&mut app);
        record_ok(
            &mut app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
        );
        record_fail(
            &mut app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
            "down",
        );
        assert!(is_visible(
            &app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery
        ));
    }
    let mut app = health_app(root);
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(!text.contains("stopped working"), "{text}");
    assert!(!text.contains("Notice -"), "{text}");
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "still down",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
}

#[test]
fn last_failed_check_announces_on_next_success_after_restart() {
    let (_temp, root) = temp_root();
    {
        let mut app = health_app(root.clone());
        install_health_writer(&mut app);
        record_fail(
            &mut app,
            HarnessKind::Copilot,
            ProviderCheckKind::Usage,
            "down",
        );
    }
    let mut app = health_app(root);
    assert!(!has_notice(
        &app,
        HarnessKind::Copilot,
        ProviderCheckKind::Usage
    ));
    record_ok(&mut app, HarnessKind::Copilot, ProviderCheckKind::Usage);
    assert!(has_notice(
        &app,
        HarnessKind::Copilot,
        ProviderCheckKind::Usage
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Usage check is now available for Copilot"),
        "{text}"
    );
}

#[test]
fn already_working_check_is_quiet_on_first_success_after_restart() {
    let (_temp, root) = temp_root();
    {
        let mut app = health_app(root.clone());
        install_health_writer(&mut app);
        record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    }
    let mut app = health_app(root);
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
}

#[test]
fn dismissed_warning_and_baseline_survive_restart_without_reimport() {
    let (_temp, root) = temp_root();
    {
        let mut app = health_app(root.clone());
        install_health_writer(&mut app);
        record_ok(
            &mut app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
        );
        record_fail(
            &mut app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
            "down",
        );
        app.dismiss_provider_check(check_key(
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
        ));
    }
    // New catalog evidence written after the baseline must not be imported.
    let mut catalog = HarnessCatalog::with_static_fallbacks();
    let claude = HarnessCatalogEntry {
        models: vec![HarnessModel::plain("claude-real")],
        generation: Some(3),
        ..Default::default()
    };
    catalog.harnesses.insert(HarnessKind::Claude, claude);
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    let mut app = health_app(root);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "down again",
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    record_fail(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery,
        "down",
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery
    ));
}

#[test]
fn notice_is_superseded_by_failure_before_and_while_visible() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down",
    );
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    assert!(has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down again",
    );
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    let text = render_to_text(&mut app, 160, 24);
    assert!(!text.contains("usage check is now available"), "{text}");
    assert!(text.contains("Codex usage check is unavailable"), "{text}");

    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    let text = render_to_text(&mut app, 160, 24);
    assert!(text.contains("usage check recovered"), "{text}");
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down once more",
    );
    let text = render_to_text(&mut app, 160, 24);
    assert!(!text.contains("usage check recovered"), "{text}");
    assert!(text.contains("Codex usage check is unavailable"), "{text}");
}

#[test]
fn closing_notice_does_not_change_check_history() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down",
    );
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    let _ = render_to_buffer(&mut app, 160, 24);
    assert!(app.notifications.action(KeyCode::Char('x')));
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down again",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
}

#[test]
fn notice_uses_thirty_second_display_and_never_replays_after_restart() {
    let (_temp, root) = temp_root();
    {
        let mut app = health_app(root.clone());
        install_health_writer(&mut app);
        record_fail(
            &mut app,
            HarnessKind::Codex,
            ProviderCheckKind::Usage,
            "down",
        );
        record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
        let _ = render_to_buffer(&mut app, 160, 24);
        let deadline = app
            .notifications
            .deadline()
            .expect("visible notice deadline");
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(remaining <= Duration::from_secs(30), "{remaining:?}");
        assert!(remaining > Duration::from_secs(25), "{remaining:?}");
    }
    let mut app = health_app(root);
    let text = render_to_text(&mut app, 160, 24);
    assert!(!text.contains("Notice -"), "{text}");
}

#[test]
fn multiple_health_warnings_show_together_and_dismiss_together() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "no models",
    );
    record_ok(&mut app, HarnessKind::Claude, ProviderCheckKind::Usage);
    record_fail(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::Usage,
        "no usage",
    );
    let text = render_to_text(&mut app, 180, 30);
    assert!(
        text.contains("Model discovery stopped working for Codex"),
        "{text}"
    );
    assert!(
        text.contains("Claude Code usage check is unavailable"),
        "{text}"
    );
    assert!(
        app.footer_message()
            .is_some_and(|(text, _)| text.contains("Model discovery stopped working for Codex"))
    );
    close_warnings(&mut app);
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(!is_visible(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::Usage
    ));
    let text = render_to_text(&mut app, 180, 30);
    assert!(!text.contains("stopped working"), "{text}");
    assert!(!text.contains("usage check is unavailable"), "{text}");
    assert!(
        app.footer_message()
            .is_none_or(|(text, _)| !text.contains("unavailable"))
    );
}

#[test]
fn passive_viewer_records_no_health() {
    let (_temp, root) = temp_root();
    let owner = test_app(root.clone());
    assert!(owner.owns_workspace());
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    record_ok(
        &mut passive,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut passive,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "down",
    );
    assert!(passive.provider_health.document.checks.is_empty());
    assert!(!has_notice(
        &passive,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    drop(owner);
}

#[test]
fn corrupted_health_state_surfaces_without_availability_warning() {
    let (_temp, root) = temp_root();
    let health_path = super::super::provider_health::path(&root);
    fs::create_dir_all(health_path.parent().unwrap()).unwrap();
    fs::write(&health_path, "not json").unwrap();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.side_panel_visible = false;
    app.open_core_tab(MainView::Dashboard);
    app.focus_pane = FocusPane::Main;
    app.project_warning = None;
    let text = render_to_text(&mut app, 160, 24);
    assert!(text.contains("Provider health state ignored"), "{text}");
    assert!(!text.contains("stopped working"), "{text}");
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    assert_eq!(fs::read_to_string(&health_path).unwrap(), "not json");
}

#[test]
fn health_persistence_failure_keeps_state_and_surfaces_diagnostic() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root.clone());
    let health_path = super::super::provider_health::path(&root);
    fs::create_dir_all(&health_path).unwrap();
    install_health_writer(&mut app);
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    app.flush_workspace_writer().unwrap();
    assert!(
        app.provider_health
            .warning
            .as_deref()
            .is_some_and(|warning| { warning.contains("Provider health save failed") })
    );
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down",
    );
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
}

#[test]
fn clearing_quota_readings_does_not_change_health() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down",
    );
    app.forget_quota(HarnessKind::Codex);
    assert!(is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
}

#[test]
fn health_state_is_isolated_per_workspace() {
    let (_temp_one, root_one) = temp_root();
    let (_temp_two, root_two) = temp_root();
    let mut first = health_app(root_one.clone());
    install_health_writer(&mut first);
    record_ok(
        &mut first,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut first,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "down",
    );
    drop(first);
    let mut second = health_app(root_two);
    record_fail(
        &mut second,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "down",
    );
    assert!(!is_visible(
        &second,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(super::super::provider_health::path(&root_one).exists());
    drop(second);
    let mut reopened = health_app(root_one);
    assert!(
        reopened
            .provider_health
            .document
            .checks
            .contains_key(&check_key(
                HarnessKind::Codex,
                ProviderCheckKind::ModelDiscovery
            ))
    );
    record_fail(
        &mut reopened,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "down",
    );
    assert!(is_visible(
        &reopened,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
}

#[test]
fn obsolete_catalog_failure_without_generation_does_not_change_health() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    app.model_catalog
        .harnesses
        .entry(HarnessKind::Codex)
        .or_default()
        .generation = Some(20);
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
        CatalogRefresh {
            muse: None,
            fresh: Vec::new(),
            catalog: HarnessCatalog::with_static_fallbacks(),
            warnings: vec![
                "Codex model discovery failed. Retaining previous choices. stale".to_owned(),
            ],
            outcomes: vec![discovery_fail(HarnessKind::Codex, "stale")],
            local_warnings: Vec::new(),
        },
    )));
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    let record = app
        .provider_health
        .document
        .checks
        .get(&check_key(
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
        ))
        .unwrap();
    assert_eq!(record.last_succeeded, Some(true));
    assert!(
        app.footer_message()
            .is_none_or(|(text, _)| !text.contains("Model discovery"))
    );
    let mut newer_catalog = app.model_catalog.clone();
    newer_catalog
        .harnesses
        .entry(HarnessKind::Codex)
        .or_default()
        .generation = Some(30);
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
        CatalogRefresh {
            muse: None,
            fresh: Vec::new(),
            catalog: newer_catalog,
            warnings: vec![
                "Codex model discovery failed. Retaining previous choices. newer".to_owned(),
            ],
            outcomes: vec![discovery_fail(HarnessKind::Codex, "newer")],
            local_warnings: Vec::new(),
        },
    )));
    let record = app
        .provider_health
        .document
        .checks
        .get(&check_key(
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
        ))
        .unwrap();
    assert_eq!(record.last_succeeded, Some(true));
}

#[test]
fn closing_warnings_panel_persists_provider_check_dismissal_across_restart() {
    let (_temp, root) = temp_root();
    {
        let mut app = health_app(root.clone());
        install_health_writer(&mut app);
        record_ok(
            &mut app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
        );
        record_fail(
            &mut app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery,
            "down",
        );
        close_warnings(&mut app);
        assert!(!is_visible(
            &app,
            HarnessKind::Codex,
            ProviderCheckKind::ModelDiscovery
        ));
    }
    let mut app = health_app(root);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "still down",
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    assert!(has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
}

#[test]
fn closing_availability_notice_with_mouse_keeps_history() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage,
        "down",
    );
    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    let buffer = render_to_buffer(&mut app, 160, 24);
    let row = row_containing(&buffer, "[x Close]").expect("availability close button");
    let text = buffer_row_text(&buffer, row, 0, buffer.area.width);
    let offset = text.find("[x Close]").unwrap();
    let column = u16::try_from(UnicodeWidthStr::width(&text[..offset])).unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), column, row));
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    let record = app
        .provider_health
        .document
        .checks
        .get(&check_key(HarnessKind::Codex, ProviderCheckKind::Usage))
        .unwrap();
    assert_eq!(record.last_succeeded, Some(true));
}

#[test]
fn health_rendering_stays_in_memory() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery,
        "down",
    );
    record_ok(&mut app, HarnessKind::Claude, ProviderCheckKind::Usage);
    record_fail(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::Usage,
        "down",
    );
    record_ok(&mut app, HarnessKind::Claude, ProviderCheckKind::Usage);
    let guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 160, 30);
    let text = buffer_to_text(&buffer);
    assert!(
        text.contains("Model discovery stopped working for Codex"),
        "{text}"
    );
    assert!(text.contains("usage check recovered"), "{text}");
    drop(guard);
}
