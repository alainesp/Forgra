use super::*;
use crate::antigravity_limits::Snapshot;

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

#[test]
fn model_discovery_warns_and_recovers_while_usage_stays_silent() {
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
    assert_eq!(
        app.provider_health.first_visible_message(),
        Some("Model discovery stopped working for Codex: no models".to_owned())
    );
    assert_eq!(
        app.footer_message(),
        Some((
            "Model discovery stopped working for Codex: no models".to_owned(),
            FooterTone::Warning
        ))
    );
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Model discovery stopped working for Codex"),
        "{text}"
    );
    assert!(!text.contains("usage check is unavailable"), "{text}");

    record_ok(&mut app, HarnessKind::Codex, ProviderCheckKind::Usage);
    assert!(!has_notice(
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
    assert_eq!(
        app.footer_message(),
        Some((
            "Model discovery stopped working for Codex: no models".to_owned(),
            FooterTone::Warning
        ))
    );
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Model discovery stopped working for Codex"),
        "{text}"
    );
    assert!(!text.contains("Usage check"), "{text}");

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
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::ModelDiscovery
    ));
    assert!(
        !app.footer_message().is_some_and(
            |(text, _)| text.contains("Model discovery") || text.contains("Usage check")
        )
    );
    let text = render_to_text(&mut app, 160, 24);
    assert!(
        text.contains("Model discovery for Codex has recovered."),
        "{text}"
    );
    assert!(!text.contains("Usage check"), "{text}");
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
    assert!(!text.contains("usage check recovered"), "{text}");
    assert!(!text.contains("Usage check"), "{text}");
    drop(guard);
}

#[test]
fn usage_failure_and_recovery_are_silent_for_every_provider() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    for provider in HarnessKind::REAL_HARNESSES {
        record_fail(&mut app, *provider, ProviderCheckKind::Usage, "down");
        assert!(
            !is_visible(&app, *provider, ProviderCheckKind::Usage),
            "{provider:?}"
        );
        assert_eq!(app.provider_health.first_visible_message(), None);
        assert!(app.provider_health.visible_checks().is_empty());
        assert!(
            !app.footer_message()
                .is_some_and(|(text, _)| text.contains("Usage check")),
            "{provider:?}"
        );
        record_ok(&mut app, *provider, ProviderCheckKind::Usage);
        assert!(
            !has_notice(&app, *provider, ProviderCheckKind::Usage),
            "{provider:?}"
        );
        assert_eq!(app.provider_health.first_visible_message(), None);
        assert!(
            !app.footer_message()
                .is_some_and(|(text, _)| text.contains("Usage check")),
            "{provider:?}"
        );
    }
    app.notifications.enqueue_availability(
        check_key(HarnessKind::Codex, ProviderCheckKind::Usage),
        AvailabilityEvent::Available,
    );
    assert!(!has_notice(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    let text = render_to_text(&mut app, 200, 30);
    assert!(!text.to_ascii_lowercase().contains("usage check"), "{text}");
}

#[test]
fn usage_outcome_does_not_change_or_write_health_state() {
    let (_temp, root) = temp_root();
    let health_path = root.join(".forgra/provider-health.json");
    fs::create_dir_all(health_path.parent().unwrap()).unwrap();
    let initial = json!({
        "version": 1,
        "baseline_complete": true,
        "checks": {}
    })
    .to_string();
    fs::write(&health_path, &initial).unwrap();
    let mut app = health_app(root);
    app.writer = Some(WorkspaceWriter::start(app.state_dir.clone()));
    let before = app.provider_health.document.clone();
    assert!(!app.provider_health.is_dirty());
    let usage_key = check_key(HarnessKind::Codex, ProviderCheckKind::Usage);
    assert_eq!(
        app.provider_health
            .record(usage_key, &CheckOutcome::failure("down")),
        None
    );
    assert_eq!(
        app.provider_health
            .record(usage_key, &CheckOutcome::Success),
        None
    );
    assert!(!app.provider_health.is_dirty());
    assert!(!app.provider_health.is_confirmed(usage_key));
    for provider in [HarnessKind::Codex, HarnessKind::Copilot] {
        record_ok(&mut app, provider, ProviderCheckKind::Usage);
        record_fail(&mut app, provider, ProviderCheckKind::Usage, "down");
        record_ok(&mut app, provider, ProviderCheckKind::Usage);
        assert!(!app.provider_health.is_dirty());
        assert!(
            !app.provider_health
                .is_confirmed(check_key(provider, ProviderCheckKind::Usage))
        );
    }
    assert_eq!(
        serde_json::to_value(&app.provider_health.document).unwrap(),
        serde_json::to_value(&before).unwrap()
    );
    for provider in [HarnessKind::Codex, HarnessKind::Copilot] {
        assert!(
            !app.provider_health
                .document
                .checks
                .contains_key(&check_key(provider, ProviderCheckKind::Usage))
        );
    }
    assert!(app.provider_health.visible_checks().is_empty());
    app.flush_workspace_writer().unwrap();
    assert_eq!(fs::read_to_string(&health_path).unwrap(), initial);
}

#[test]
fn legacy_usage_entry_loads_inert_and_is_preserved_on_model_save() {
    let (_temp, root) = temp_root();
    let legacy_entry = json!({
        "ever_succeeded": true,
        "last_succeeded": false,
        "warning_dismissed": false,
        "detail": "no usage"
    });
    let health_path = root.join(".forgra/provider-health.json");
    fs::create_dir_all(health_path.parent().unwrap()).unwrap();
    fs::write(
        &health_path,
        json!({
            "version": 1,
            "baseline_complete": true,
            "checks": { "codex:usage": legacy_entry.clone() }
        })
        .to_string(),
    )
    .unwrap();
    let mut app = health_app(root);
    let usage_key = check_key(HarnessKind::Codex, ProviderCheckKind::Usage);
    assert_eq!(
        app.provider_health.document.checks.get(&usage_key),
        Some(&PersistedCheck {
            ever_succeeded: true,
            last_succeeded: Some(false),
            warning_dismissed: false,
            detail: Some("no usage".to_owned()),
        })
    );
    assert!(!is_visible(
        &app,
        HarnessKind::Codex,
        ProviderCheckKind::Usage
    ));
    assert_eq!(app.provider_health.first_visible_message(), None);
    assert!(app.provider_health.visible_checks().is_empty());
    assert!(!app.provider_health.is_dirty());

    app.writer = Some(WorkspaceWriter::start(app.state_dir.clone()));
    app.dismiss_provider_check(usage_key);
    record_ok(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery,
    );
    record_fail(
        &mut app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery,
        "down",
    );
    let saved = serde_json::to_value(&app.provider_health.document).unwrap();
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["checks"]["codex:usage"], legacy_entry);
    assert!(is_visible(
        &app,
        HarnessKind::Claude,
        ProviderCheckKind::ModelDiscovery
    ));
    app.flush_workspace_writer().unwrap();
    let saved_on_disk: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&health_path).unwrap()).unwrap();
    assert_eq!(saved_on_disk["version"], 1);
    assert_eq!(saved_on_disk["checks"]["codex:usage"], legacy_entry);
    assert!(
        saved_on_disk["checks"]
            .get("claude:model_discovery")
            .is_some()
    );
}

#[test]
fn usage_stale_footer_and_detail_rendering_continue() {
    let (_temp, root) = temp_root();
    let mut app = health_app(root);
    record_ok(&mut app, HarnessKind::Antigravity, ProviderCheckKind::Usage);
    record_fail(
        &mut app,
        HarnessKind::Antigravity,
        ProviderCheckKind::Usage,
        "down",
    );
    assert!(!has_notice(
        &app,
        HarnessKind::Antigravity,
        ProviderCheckKind::Usage
    ));
    assert_eq!(app.provider_health.first_visible_message(), None);

    app.composer.mode = ComposerMode::Interactive;
    app.composer.interactive_harness = InteractiveHarness::Antigravity;
    app.composer
        .targets
        .entry(InteractiveHarness::Antigravity)
        .or_default()
        .model = Some("Gemini".to_owned());
    let snapshot: Snapshot = serde_json::from_value(json!({
        "model": {"id": "Gemini 4 Neon (XHigh)"},
        "quota": {
            "gemini-5h": {"remaining_fraction": 0.82, "reset_in_seconds": 180},
            "gemini-weekly": {"remaining_fraction": 0.64, "reset_time": "2099-12-31T16:00:00Z"}
        }
    }))
    .unwrap();
    app.agy_limits.finish(Ok(snapshot), 100);
    app.agy_limits.finish(Err("please sign in".into()), 210);
    app.sync_limit_relevance();
    assert!(
        app.agy_limits
            .footer_entries(279)
            .contains(&"Agy 5h 82% wk 64% stale".into())
    );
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
    assert!(lines.contains("Stale balances"), "{lines}");
    assert!(lines.contains("please sign in"), "{lines}");

    let text = render_to_text(&mut app, 200, 30);
    assert!(!text.contains("usage check is unavailable"), "{text}");
    assert!(!text.contains("Usage check"), "{text}");
}
