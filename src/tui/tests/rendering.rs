use super::*;

#[test]
fn footer_message_uses_priority_order() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    app.git_warning = Some("git warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("git warning".to_owned(), FooterTone::Warning)
    );

    app.model_catalog_warning = Some("model warning".to_owned());
    app.model_catalog_local_warning = Some("model warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("model warning".to_owned(), FooterTone::Warning)
    );

    app.config_warning = Some("config warning".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("config warning".to_owned(), FooterTone::Warning)
    );

    app.status_message = Some("status message".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("status message".to_owned(), FooterTone::Success)
    );

    app.error_message = Some("error message".to_owned());
    assert_eq!(
        app.footer_message().unwrap(),
        ("error message".to_owned(), FooterTone::Error)
    );
}

#[test]
fn doctor_status_footer_text_covers_pending_ok_missing_and_not_run() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.doctor_pending = true;

    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor running".to_owned(), FooterTone::Warning)
    );

    app.doctor_pending = false;
    app.doctor_report = Some(doctor_report(true, true));
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor ok".to_owned(), FooterTone::Success)
    );

    app.doctor_report = Some(doctor_report(false, false));
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        (
            "doctor missing 1 tools, 1 harnesses".to_owned(),
            FooterTone::Error
        )
    );

    app.doctor_report = None;
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor not run".to_owned(), FooterTone::Muted)
    );
}

#[test]
fn tracker_sync_warning_only_success_is_not_shadowed_by_green_status() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    let stale_status = "tracker sync: 1 imported, 0 updated, 0 auto-started".to_owned();
    app.status_message = Some(stale_status.clone());
    app.last_tracker_sync_status = Some(stale_status);
    let report = crate::connectors::ConnectorsSyncReport::from_reports(vec![connector_sync_entry(
        "github",
        crate::connectors::TrackerProvider::GitHub,
        "ok",
        None,
        &["stale-backlog-item"],
        1,
        0,
    )]);
    send_tracker_sync(&mut app, false, Ok(report));

    let warning = app.github_sync_warning.clone().expect("sync warning");
    assert!(warning.contains("with warnings"), "{warning}");
    assert!(warning.contains("stale-backlog-item"), "{warning}");
    assert!(app.error_message.is_none());
    assert!(
        app.status_message.is_none(),
        "green status must not shadow warning"
    );
    assert!(matches!(
        &app.github_sync_feedback,
        Some(crate::tui::app::TrackerSyncFeedback::Warning(text)) if text == &warning
    ));
    assert_eq!(
        app.footer_message(),
        Some((warning.clone(), FooterTone::Warning))
    );

    // Background warning preserves an unrelated green status, while a manual
    // sync clears any status so the warning stays visible in the footer.
    app.status_message = Some("saved settings".to_owned());
    let report = crate::connectors::ConnectorsSyncReport::from_reports(vec![connector_sync_entry(
        "github",
        crate::connectors::TrackerProvider::GitHub,
        "ok",
        None,
        &["stale-backlog-item"],
        1,
        0,
    )]);
    send_tracker_sync(&mut app, false, Ok(report.clone()));
    assert_eq!(app.status_message.as_deref(), Some("saved settings"));

    send_tracker_sync(&mut app, true, Ok(report));
    assert!(app.status_message.is_none());
    assert_eq!(app.footer_message(), Some((warning, FooterTone::Warning)));
}

#[test]
fn tracker_sync_partial_failure_reports_both_outcomes_without_green_status() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    let report = crate::connectors::ConnectorsSyncReport::from_reports(vec![
        connector_sync_entry(
            "github",
            crate::connectors::TrackerProvider::GitHub,
            "ok",
            None,
            &[],
            2,
            1,
        ),
        connector_sync_entry(
            "jira",
            crate::connectors::TrackerProvider::Jira,
            "failed",
            Some("jira-unavailable"),
            &[],
            0,
            0,
        ),
    ]);
    send_tracker_sync(&mut app, false, Ok(report));

    let error = app.error_message.clone().expect("partial failure error");
    assert!(
        error.contains("1 ok (2 imported, 1 updated, 0 auto-started), 1 failed"),
        "{error}"
    );
    assert!(error.contains("jira-unavailable"), "{error}");
    assert!(app.status_message.is_none());
    assert_eq!(app.github_sync_warning.as_deref(), Some(error.as_str()));
    assert!(matches!(
        &app.github_sync_feedback,
        Some(crate::tui::app::TrackerSyncFeedback::Failed(text)) if text == &error
    ));
    assert_eq!(
        app.footer_message(),
        Some((error.clone(), FooterTone::Error))
    );

    app.error_message = None;
    assert_eq!(app.footer_message(), Some((error, FooterTone::Warning)));
}
