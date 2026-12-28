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

    let mut trust_report = doctor_report(true, true);
    trust_report
        .config_trust_warnings
        .push("untrusted Codex config".to_owned());
    app.doctor_report = Some(trust_report);
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        (
            "doctor warning 1 config trust".to_owned(),
            FooterTone::Warning
        )
    );

    app.doctor_report = None;
    assert_eq!(
        app.footer_field(FooterField::DoctorStatus).unwrap(),
        ("doctor not run".to_owned(), FooterTone::Muted)
    );
}
