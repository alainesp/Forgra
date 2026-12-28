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
