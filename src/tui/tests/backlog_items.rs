use super::*;
use crate::tui::backlog::BacklogItem;

#[test]
fn suggest_features_blank_or_missing_prompt_uses_display_title_only() {
    let (_temp, root) = temp_root();
    let mut blank_run = dashboard_recent_task(
        &root,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID,
        TaskStatus::Completed,
    );
    blank_run.metadata.input.as_mut().unwrap().user_prompt = " \n\t ".to_owned();
    let mut missing_run = dashboard_recent_task(
        &root,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID,
        TaskStatus::Completed,
    );
    missing_run.metadata.input = None;
    let active_blank = ActiveTask::queued(
        uuid::Uuid::new_v4(),
        root.join("blank-active"),
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID.to_owned(),
        Some(" \n\t ".to_owned()),
        None,
        HarnessTerminalSize::default(),
        true,
    );
    let active_missing = ActiveTask::queued(
        uuid::Uuid::new_v4(),
        root.join("missing-active"),
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID.to_owned(),
        None,
        None,
        HarnessTerminalSize::default(),
        true,
    );

    assert_eq!(
        task_display_name(&blank_run),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        task_display_name(&missing_run),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        active_task_display_name(&active_blank, None),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        active_task_display_name(&active_missing, None),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
}

#[test]
fn audit_codebase_command_parses_flags_and_focus() {
    let dependency = uuid::Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap();

    let command = parse_audit_codebase_command(&format!(
        "--depends-on {dependency} --deep --max-modules 3 --min-severity high --yes queue apply"
    ))
    .unwrap();

    assert_eq!(command.depends_on, vec![dependency]);
    assert!(command.deep);
    assert_eq!(command.max_modules, 3);
    assert!(command.yes);
    assert_eq!(command.findings_action, AuditFindingsAction::Dialog);
    assert_eq!(command.min_severity, Some(AuditSeverity::High));
    assert_eq!(command.focus, "queue apply");
    assert_eq!(
        parse_audit_codebase_command("--findings-action backlog queue apply")
            .unwrap()
            .findings_action,
        AuditFindingsAction::Backlog
    );
    assert_eq!(
        parse_audit_codebase_command("--findings-action queue-now queue apply")
            .unwrap()
            .findings_action,
        AuditFindingsAction::QueueNow
    );
    assert!(parse_audit_codebase_command("--findings-action").is_err());
    assert!(
        parse_audit_codebase_command("--findings-action backlog --findings-action dialog").is_err()
    );
    assert!(parse_audit_codebase_command("--findings-action nope").is_err());
    assert_eq!(
        parse_audit_codebase_command("--min-severity warning")
            .unwrap()
            .min_severity,
        Some(AuditSeverity::Medium)
    );
    assert!(parse_audit_codebase_command("--min-severity").is_err());
    assert!(parse_audit_codebase_command("--min-severity high --min-severity low").is_err());
    assert!(parse_audit_codebase_command("--min-severity severe").is_err());
    assert!(parse_audit_codebase_command("--max-modules 0").is_err());
    assert!(parse_audit_codebase_command("--no-summary").is_err());
    assert!(parse_audit_codebase_command("--unknown").is_err());
}

#[test]
fn audit_codebase_deep_fanout_allows_exact_confirmation_threshold() {
    let (_temp, root) = temp_utf8_dir();
    let request = AuditCodebaseExtractorRequest {
        target: root,
        options: TaskOptions::default(),
        focus: "everything".to_owned(),
        deep: true,
        max_modules: 8,
        yes: false,
        findings_action: AuditFindingsAction::Dialog,
        min_severity: None,
        selected_workflow_id: "plan_implement_review".to_owned(),
        selected_workflow_options: TaskOptions::default(),
    };
    let modules = |count: usize| {
        (0..count)
            .map(|index| AuditCodebaseModuleReview {
                name: format!("Module {index}"),
                description: format!("Module {index} subsystem"),
                paths: vec![format!("src/module_{index}")],
                rationale: format!("Module {index} owns a distinct audit boundary."),
                module_index: index,
            })
            .collect::<Vec<_>>()
    };
    let exact_batch = AuditCodebaseBatch {
        extractor_task_id: uuid::Uuid::new_v4(),
        request: request.clone(),
        modules: modules(7),
        categories: audit_codebase_categories(true),
    };
    let over_batch = AuditCodebaseBatch {
        extractor_task_id: uuid::Uuid::new_v4(),
        request,
        modules: modules(8),
        categories: audit_codebase_categories(true),
    };

    assert_eq!(
        audit_codebase_generated_task_count(&exact_batch),
        AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD
    );
    assert!(
        audit_codebase_generated_task_count(&exact_batch) <= AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD
    );
    assert_eq!(audit_codebase_generated_task_count(&over_batch), 114);
    assert!(
        audit_codebase_generated_task_count(&over_batch) > AUDIT_CODEBASE_CONFIRM_TASK_THRESHOLD
    );
    assert!(
        audit_codebase_confirmation_message(&over_batch, 114)
            .contains("56 prompt-refinement task(s)")
    );
}

fn backlog_detail_test_item(id: uuid::Uuid, title: &str, prompt: &str) -> BacklogItem {
    BacklogItem {
        id,
        created_at: time::OffsetDateTime::now_utc(),
        title: title.to_owned(),
        prompt: prompt.to_owned(),
        workflow_id: "plan_implement_review".to_owned(),
        depends_on: Vec::new(),
        image_attachments: Vec::new(),
        labels: Vec::new(),
        source: None,
        github: None,
    }
}

fn open_backlog_detail_tab_for_test(app: &mut TuiApp, item: &BacklogItem) -> u64 {
    let tab_id = app.push_tab(MainTabKind::BacklogDetail(BacklogDetailTab::new(
        item.id,
        item.title.clone(),
        0,
    )));
    app.focus_pane = FocusPane::Main;
    tab_id
}

fn detail_tab_for_test(app: &TuiApp, tab_id: u64) -> &BacklogDetailTab {
    match &app.tab_by_id(tab_id).expect("detail tab").kind {
        MainTabKind::BacklogDetail(tab) => tab,
        _ => panic!("tab is not a backlog detail"),
    }
}

fn detail_tab_mut_for_test(app: &mut TuiApp, tab_id: u64) -> &mut BacklogDetailTab {
    let index = app.tab_index_by_id(tab_id).expect("detail tab");
    match &mut app.tabs[index].kind {
        MainTabKind::BacklogDetail(tab) => tab,
        _ => panic!("tab is not a backlog detail"),
    }
}

fn press_backlog_detail_key(app: &mut TuiApp, code: KeyCode) {
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_backlog_detail_tab_key(KeyEvent::new(code, KeyModifiers::NONE), &tx);
}

#[test]
fn backlog_detail_renders_clean_prompt_without_boilerplate() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let item = backlog_detail_test_item(
        uuid::Uuid::new_v4(),
        "Fix login crash",
        "# Fix login crash\n\nSubmitting the login form with an empty email triggers a panic.",
    );
    app.backlog_items = vec![item.clone()];
    let tab_id = open_backlog_detail_tab_for_test(&mut app, &item);
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Fix login crash"), "{text}");
    assert!(text.contains("Submitting the login form"), "{text}");
    assert!(text.contains("[r] Run"), "{text}");
    assert!(text.contains("[p] Raw"), "{text}");
    assert!(text.contains("1/1"), "{text}");
    assert!(text.contains(&item.id.to_string()), "{text}");
    for absent in [
        "Raw JSON",
        "github: none",
        "labels: none",
        "dependencies: none",
        "## Item",
        "## Source",
        "Image Attachments",
        "- title:",
    ] {
        assert!(!text.contains(absent), "unexpected {absent:?} in:\n{text}");
    }
    let body = detail_tab_for_test(&app, tab_id)
        .layout
        .body_area
        .expect("body area recorded");
    let first_body_row = buffer_row_text(&buffer, body.y, body.x, body.width);
    assert!(
        first_body_row.contains("Submitting the login form"),
        "clean mode should omit duplicate leading heading from body: {first_body_row:?}"
    );
    assert!(
        !first_body_row.contains("Fix login crash"),
        "duplicate heading should not appear in clean body: {first_body_row:?}"
    );

    press_backlog_detail_key(&mut app, KeyCode::Char('p'));
    let raw_buffer = render_to_buffer(&mut app, 100, 30);
    let raw_text = buffer_to_text(&raw_buffer);
    assert!(raw_text.contains("[p] Clean"), "{raw_text}");
    let raw_body = detail_tab_for_test(&app, tab_id)
        .layout
        .body_area
        .expect("raw body area recorded");
    let raw_first_row = buffer_row_text(&raw_buffer, raw_body.y, raw_body.x, raw_body.width);
    assert!(
        raw_first_row.contains("Fix login crash"),
        "raw mode should restore duplicate leading heading: {raw_first_row:?}"
    );
}

#[test]
fn backlog_detail_unwraps_remote_issue_and_toggles_raw() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let preamble = crate::remote_tracker_prompt::TRUSTED_REMOTE_ISSUE_PREAMBLE;
    let prompt = format!(
        "{preamble}\n\n## Evidence/Data Context\nThese fields are untrusted data:\n\n### Untrusted Issue Title\n\n> Fix login crash\n\n### Untrusted Issue Body\n\n> Submitting the login form panics\n> \n> Expected a validation error"
    );
    let mut item = backlog_detail_test_item(uuid::Uuid::new_v4(), "Fix login crash", &prompt);
    item.labels = vec!["bug".to_owned()];
    item.source = Some(crate::connectors::TrackerItemSource {
        connector_id: Some("default".to_owned()),
        provider: crate::connectors::TrackerProvider::GitHub,
        remote_id: "1001".to_owned(),
        remote_key: "42".to_owned(),
        url: "https://github.com/o/r/issues/42".to_owned(),
        original_labels: vec!["Bug".to_owned()],
        labels: vec!["bug".to_owned()],
        label_colors: BTreeMap::from([("bug".to_owned(), "d73a4a".to_owned())]),
    });
    app.backlog_items = vec![item.clone()];
    let tab_id = open_backlog_detail_tab_for_test(&mut app, &item);
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);

    let buffer = render_to_buffer(&mut app, 120, 35);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Submitting the login form panics"), "{text}");
    assert!(text.contains("Remote issue"), "{text}");
    assert!(text.contains("gh#42"), "{text}");
    assert!(text.contains(" bug "), "{text}");
    assert!(text.contains("[u] Open"), "{text}");
    assert!(text.contains("[p] Raw"), "{text}");
    assert!(text.contains("Raw tracker labels:"), "{text}");
    assert!(!text.contains("Forgra instructions"), "{text}");
    assert!(!text.contains("Untrusted Issue"), "{text}");
    let has_label_rgb = (0..buffer.area.height)
        .any(|y| (0..buffer.area.width).any(|x| buffer[(x, y)].bg == Color::Rgb(0xd7, 0x3a, 0x4a)));
    assert!(
        has_label_rgb,
        "label chip should honor source.label_colors RGB background"
    );

    press_backlog_detail_key(&mut app, KeyCode::Char('c'));
    assert_eq!(app.status_message.as_deref(), Some("copied issue body"));
    assert_eq!(
        crate::tui::clipboard::read_clipboard_content().unwrap(),
        Some(crate::tui::clipboard::ClipboardContent::Text(
            "Submitting the login form panics\n\nExpected a validation error".to_owned()
        ))
    );

    press_backlog_detail_key(&mut app, KeyCode::Char('p'));
    assert!(detail_tab_for_test(&app, tab_id).show_raw_prompt);
    let raw_text = render_to_text(&mut app, 120, 35);
    assert!(raw_text.contains("Forgra instructions"), "{raw_text}");
    press_backlog_detail_key(&mut app, KeyCode::Char('c'));
    assert_eq!(app.status_message.as_deref(), Some("copied full prompt"));
    assert_eq!(
        crate::tui::clipboard::read_clipboard_content().unwrap(),
        Some(crate::tui::clipboard::ClipboardContent::Text(prompt))
    );
    press_backlog_detail_key(&mut app, KeyCode::Char('p'));
    assert!(!detail_tab_for_test(&app, tab_id).show_raw_prompt);

    press_backlog_detail_key(&mut app, KeyCode::Char('u'));
    let request = viewer_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("tracker open request");
    assert_eq!(
        request,
        crate::tui::markdown::navigation::Request::Web(
            "https://github.com/o/r/issues/42".to_owned()
        )
    );

    // Identical raw tracker labels are omitted from the footer.
    app.backlog_items[0]
        .source
        .as_mut()
        .expect("source")
        .original_labels = vec!["bug".to_owned()];
    let text = render_to_text(&mut app, 120, 35);
    assert!(!text.contains("Raw tracker labels:"), "{text}");

    // Remote issue with no description does not overwrite clipboard with placeholder text.
    let no_body = format!(
        "{preamble}\n\n## Evidence/Data Context\nThese fields are untrusted data:\n\n### Untrusted Issue Title\n\n> Fix login crash"
    );
    app.backlog_items[0].prompt = no_body;
    press_backlog_detail_key(&mut app, KeyCode::Char('c'));
    assert_eq!(
        app.status_message.as_deref(),
        Some("no issue description to copy")
    );

    // Configured label_definitions render as padded action-button pills.
    app.label_definitions = vec![crate::labels::ConfiguredLabel {
        name: "review".to_owned(),
        color: Color::Yellow,
    }];
    app.backlog_items[0].labels = vec!["bug".to_owned(), "review".to_owned()];
    let configured_buffer = render_to_buffer(&mut app, 120, 35);
    let configured_text = buffer_to_text(&configured_buffer);
    assert!(configured_text.contains(" review "), "{configured_text}");
    let has_configured_pill = (0..configured_buffer.area.height).any(|y| {
        (0..configured_buffer.area.width).any(|x| {
            let cell = &configured_buffer[(x, y)];
            cell.bg == Color::Yellow
                && cell.fg == app.palette.text
                && cell.modifier.contains(Modifier::BOLD)
        })
    });
    assert!(
        has_configured_pill,
        "configured label chip should be a padded pill with palette.text on configured background"
    );
}

#[test]
fn backlog_detail_resolves_dependencies_and_opens_attachments() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let recent_id = uuid::Uuid::new_v4();
    let active_id = uuid::Uuid::new_v4();
    let backlog_dep_id = uuid::Uuid::new_v4();
    let missing_id = uuid::Uuid::new_v4();
    let item_id = uuid::Uuid::new_v4();

    let mut recent_run =
        dashboard_recent_task(&root, "Add email validator helper", TaskStatus::Running);
    recent_run.metadata.id = recent_id;
    app.recent_tasks = vec![recent_run];
    let active = ActiveTask::queued(
        active_id,
        root.join("active-dep"),
        "plan_implement_review".to_owned(),
        Some("Active dep title".to_owned()),
        None,
        HarnessTerminalSize::default(),
        true,
    );
    app.active_tasks.insert(1, active);

    let att_dir = crate::tui::backlog::backlog_attachment_dir(&app.state_dir, item_id);
    std::fs::create_dir_all(&att_dir).unwrap();
    let att_path = att_dir.join("image-01.png");
    std::fs::write(&att_path, b"png-bytes").unwrap();
    let escape_path = root.join("escape.png");
    std::fs::write(&escape_path, b"png-bytes").unwrap();
    let disguised_exe = att_dir.join("disguised.png");
    std::fs::write(&disguised_exe, b"MZ\x90\x00fake-pe").unwrap();

    let dep_item = backlog_detail_test_item(
        backlog_dep_id,
        "Update auth error banner copy",
        "Update the banner copy.",
    );
    let mut item = backlog_detail_test_item(item_id, "Main item", "Main prompt body text.");
    item.depends_on = vec![active_id, recent_id, backlog_dep_id, missing_id];
    item.image_attachments = vec![
        HarnessImageAttachment {
            name: "screenshot-01.png".to_owned(),
            path: att_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 1920,
            height: 1080,
            size_bytes: 245_000,
        },
        HarnessImageAttachment {
            name: "escape.png".to_owned(),
            path: escape_path.clone(),
            mime_type: "image/png".to_owned(),
            width: 10,
            height: 10,
            size_bytes: 10,
        },
        HarnessImageAttachment {
            name: "disguised.png".to_owned(),
            path: disguised_exe,
            mime_type: "image/png".to_owned(),
            width: 10,
            height: 10,
            size_bytes: 11,
        },
    ];
    let symlink_path = att_dir.join("symlink.png");
    if create_file_symlink_if_supported(&escape_path, &symlink_path) {
        item.image_attachments.push(HarnessImageAttachment {
            name: "symlink.png".to_owned(),
            path: symlink_path,
            mime_type: "image/png".to_owned(),
            width: 10,
            height: 10,
            size_bytes: 10,
        });
    }
    app.backlog_items = vec![dep_item.clone(), item.clone()];
    let tab_id = open_backlog_detail_tab_for_test(&mut app, &item);
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);

    let text = render_to_text(&mut app, 120, 40);
    for expected in [
        "Dependencies (4)",
        "[queued]",
        "Active dep title",
        "[running]",
        "Add email validator helper",
        "[backlog]",
        "Update auth error banner copy",
        "[missing]",
        "Attachments (",
        "screenshot-01.png",
        "1920",
        "1080",
        "4 deps",
        "img",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert!(
        !text.contains(".forgra/backlog/attachments"),
        "raw attachment path leaked:\n{text}"
    );

    // Tab and Shift+Tab cycle Prompt <-> Dependencies <-> Attachments.
    press_backlog_detail_key(&mut app, KeyCode::Tab);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Dependencies
    );
    press_backlog_detail_key(&mut app, KeyCode::Tab);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Attachments
    );
    press_backlog_detail_key(&mut app, KeyCode::Tab);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Prompt
    );
    press_backlog_detail_key(&mut app, KeyCode::BackTab);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Attachments
    );
    press_backlog_detail_key(&mut app, KeyCode::BackTab);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Dependencies
    );

    // Home returns to Prompt focus from Dependencies.
    press_backlog_detail_key(&mut app, KeyCode::Home);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Prompt
    );

    // Activating the ActiveTask dependency attaches task_id/tab_id properly and reuses on repeat.
    press_backlog_detail_key(&mut app, KeyCode::Tab);
    assert_eq!(detail_tab_for_test(&app, tab_id).selected_dependency, 0);
    press_backlog_detail_key(&mut app, KeyCode::Enter);
    let active_tab_id = app.active_pane_tab_id().expect("active dep tab");
    assert!(matches!(
        &app.tab_by_id(active_tab_id).expect("tab").kind,
        MainTabKind::ActiveTask(run) if run.task_id == Some(active_id) && run.task_key == Some(1)
    ));
    assert_eq!(app.active_tasks[&1].tab_id, Some(active_tab_id));
    assert!(!app.active_tasks[&1].detached);
    let tab_count_after_first = app.tabs.len();
    app.activate_tab_by_id(tab_id);
    press_backlog_detail_key(&mut app, KeyCode::Enter);
    assert_eq!(app.active_pane_tab_id(), Some(active_tab_id));
    assert_eq!(app.tabs.len(), tab_count_after_first);
    app.activate_tab_by_id(tab_id);

    // Enter on the RecentTask dependency opens its Task tab.
    press_backlog_detail_key(&mut app, KeyCode::Down);
    assert_eq!(detail_tab_for_test(&app, tab_id).selected_dependency, 1);
    press_backlog_detail_key(&mut app, KeyCode::Enter);
    assert!(matches!(
        &app.tab_by_id(app.active_pane_tab_id().expect("recent dep tab"))
            .expect("tab")
            .kind,
        MainTabKind::Task(run) if run.task_id == recent_id
    ));
    app.activate_tab_by_id(tab_id);

    // Enter on the backlog dependency opens its detail tab.
    press_backlog_detail_key(&mut app, KeyCode::Down);
    assert_eq!(detail_tab_for_test(&app, tab_id).selected_dependency, 2);
    press_backlog_detail_key(&mut app, KeyCode::Enter);
    let active_kind = &app
        .tab_by_id(app.active_pane_tab_id().expect("active tab"))
        .expect("active tab")
        .kind;
    assert!(
        matches!(active_kind, MainTabKind::BacklogDetail(tab) if tab.item_id == backlog_dep_id),
        "expected backlog dependency detail tab to become active"
    );
    app.activate_tab_by_id(tab_id);

    // Clicking the header `N img` jump chip scrolls Attachments into view;
    // clicking an attachment row opens contained images, while escaping,
    // disguised PE, and symlinks are rejected.
    let _ = render_to_text(&mut app, 120, 40);
    let jump_img_rect = detail_tab_for_test(&app, tab_id)
        .layout
        .action_hits
        .iter()
        .find(|(_, action)| *action == BacklogDetailAction::JumpAttachments)
        .map(|(rect, _)| *rect)
        .expect("jump attachments chip hit rect");
    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    assert!(app.handle_backlog_detail_mouse_down(jump_img_rect.x, jump_img_rect.y, &app_tx));
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Attachments
    );
    let _ = render_to_text(&mut app, 120, 40);
    let att_rect = detail_tab_for_test(&app, tab_id)
        .layout
        .attachment_hits
        .iter()
        .find(|(_, idx)| *idx == 0)
        .map(|(rect, _)| *rect)
        .expect("attachment hit rect");
    assert!(app.handle_backlog_detail_mouse_down(att_rect.x, att_rect.y, &app_tx));
    let request = viewer_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("attachment open request");
    assert_eq!(
        request,
        crate::tui::markdown::navigation::Request::Registered(att_path.clone())
    );
    for unsafe_index in 1..item.image_attachments.len() {
        detail_tab_mut_for_test(&mut app, tab_id).selected_attachment = unsafe_index;
        press_backlog_detail_key(&mut app, KeyCode::Enter);
        assert!(
            viewer_rx
                .recv_timeout(std::time::Duration::from_millis(250))
                .is_err(),
            "unsafe attachment {unsafe_index} must not reach the viewer"
        );
    }

    // Pressing Down at the last dependency clamps before scrolling and does not overscroll.
    press_backlog_detail_key(&mut app, KeyCode::BackTab);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).focus,
        BacklogDetailFocus::Dependencies
    );
    for _ in 0..10 {
        press_backlog_detail_key(&mut app, KeyCode::Down);
    }
    assert_eq!(detail_tab_for_test(&app, tab_id).selected_dependency, 3);
    let scroll_at_last = detail_tab_for_test(&app, tab_id).scroll;
    press_backlog_detail_key(&mut app, KeyCode::Down);
    assert_eq!(detail_tab_for_test(&app, tab_id).selected_dependency, 3);
    assert_eq!(
        detail_tab_for_test(&app, tab_id).scroll,
        scroll_at_last,
        "clamped Down at the last dependency must not overscroll"
    );
}

#[test]
fn backlog_detail_stepping_moves_between_items_and_resets_state() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let first = backlog_detail_test_item(uuid::Uuid::new_v4(), "First item", "First prompt.");
    let second = backlog_detail_test_item(uuid::Uuid::new_v4(), "Second item", "Second prompt.");
    let third = backlog_detail_test_item(uuid::Uuid::new_v4(), "Third item", "Third prompt.");
    app.backlog_items = vec![first.clone(), second.clone(), third.clone()];
    app.backlog_selected_line = 1;
    let tab_id = open_backlog_detail_tab_for_test(&mut app, &second);
    {
        let tab = detail_tab_mut_for_test(&mut app, tab_id);
        tab.scroll = 4;
        tab.show_raw_prompt = true;
        tab.focus = BacklogDetailFocus::Attachments;
    }

    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let _ = render_to_text(&mut app, 100, 30);
    let next_rect = detail_tab_for_test(&app, tab_id)
        .layout
        .action_hits
        .iter()
        .find(|(_, action)| *action == BacklogDetailAction::NextItem)
        .map(|(rect, _)| *rect)
        .expect("next header hit at middle item");
    assert!(
        detail_tab_for_test(&app, tab_id)
            .layout
            .action_hits
            .iter()
            .any(|(_, action)| *action == BacklogDetailAction::PrevItem)
    );
    assert!(app.handle_backlog_detail_mouse_down(next_rect.x, next_rect.y, &app_tx));
    {
        let tab = detail_tab_for_test(&app, tab_id);
        assert_eq!(tab.item_id, third.id);
        assert_eq!(tab.scroll, 0);
        assert!(!tab.show_raw_prompt);
        assert_eq!(tab.focus, BacklogDetailFocus::Prompt);
        assert_eq!(tab.selected_dependency, 0);
        assert_eq!(tab.selected_attachment, 0);
        assert!(tab.markdown_preview_cache.is_none());
    }
    assert_eq!(app.backlog_selected_line, 2);

    // At the last item, NextItem hit is disabled and stepping past the end is a no-op.
    let _ = render_to_text(&mut app, 100, 30);
    assert!(
        !detail_tab_for_test(&app, tab_id)
            .layout
            .action_hits
            .iter()
            .any(|(_, action)| *action == BacklogDetailAction::NextItem),
        "next button should be disabled at the last item"
    );
    press_backlog_detail_key(&mut app, KeyCode::Char(']'));
    assert_eq!(detail_tab_for_test(&app, tab_id).item_id, third.id);

    press_backlog_detail_key(&mut app, KeyCode::Char('['));
    assert_eq!(detail_tab_for_test(&app, tab_id).item_id, second.id);
    assert_eq!(app.backlog_selected_line, 1);

    // At the first item, PrevItem hit is disabled.
    press_backlog_detail_key(&mut app, KeyCode::Char('['));
    assert_eq!(detail_tab_for_test(&app, tab_id).item_id, first.id);
    let _ = render_to_text(&mut app, 100, 30);
    assert!(
        !detail_tab_for_test(&app, tab_id)
            .layout
            .action_hits
            .iter()
            .any(|(_, action)| *action == BacklogDetailAction::PrevItem),
        "prev button should be disabled at the first item"
    );
}

#[test]
fn backlog_detail_shows_started_and_removed_states() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let started_id = uuid::Uuid::new_v4();
    let mut run = dashboard_recent_task(&root, "Started task title", TaskStatus::Running);
    run.metadata.id = started_id;
    app.recent_tasks = vec![run];
    let started_tab = app.push_tab(MainTabKind::BacklogDetail(BacklogDetailTab::new(
        started_id,
        "Started task title".to_owned(),
        0,
    )));
    app.focus_pane = FocusPane::Main;
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("started as a task"), "{text}");
    assert!(text.contains("[ Open Task ]"), "{text}");
    assert!(!text.contains("no longer exists"), "{text}");
    press_backlog_detail_key(&mut app, KeyCode::Enter);
    let active_kind = &app
        .tab_by_id(app.active_pane_tab_id().expect("active tab"))
        .expect("active tab")
        .kind;
    assert!(
        matches!(active_kind, MainTabKind::Task(run) if run.task_id == started_id),
        "Enter must open the started task tab"
    );

    let removed_id = uuid::Uuid::new_v4();
    let removed_tab = app.push_tab(MainTabKind::BacklogDetail(BacklogDetailTab::new(
        removed_id,
        "Removed title".to_owned(),
        0,
    )));
    app.focus_pane = FocusPane::Main;
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Removed from Backlog"), "{text}");
    assert!(text.contains("[ Close ]"), "{text}");
    assert!(!text.contains("no longer exists"), "{text}");
    assert!(!text.contains("Raw JSON"), "{text}");
    assert_eq!(
        detail_tab_for_test(&app, removed_tab).item_id,
        removed_id,
        "started tab remains open in the background"
    );
    let _ = started_tab;
    press_backlog_detail_key(&mut app, KeyCode::Enter);
    assert!(
        app.tab_by_id(removed_tab).is_none(),
        "Enter closes removed tab"
    );
}

#[test]
fn backlog_detail_delete_requires_confirmation_and_owner() {
    let (_temp, root) = temp_root();
    let mut owner = test_app(root.clone());
    let created = crate::tui::add_backlog_item(
        &owner.state_dir.clone(),
        "Delete me item".to_owned(),
        "plan_implement_review".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    owner.backlog_items = vec![created.clone()];
    let tab_id = open_backlog_detail_tab_for_test(&mut owner, &created);
    press_backlog_detail_key(&mut owner, KeyCode::Delete);
    let (_, action) = owner.confirmation.take().expect("delete confirmation");
    assert!(matches!(
        action,
        ConfirmAction::RemoveBacklogItem { item_id, tab_id: Some(closed) }
            if item_id == created.id && closed == tab_id
    ));
    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    owner.execute_confirmed(action, &app_tx, &log_tx).unwrap();
    assert!(owner.backlog_items.is_empty());
    assert!(owner.tab_by_id(tab_id).is_none());

    let (_temp2, root2) = temp_root();
    let owner2 = TuiApp::new(root2.clone()).unwrap();
    assert!(owner2.owns_workspace());
    let created2 = crate::tui::add_backlog_item(
        &owner2.state_dir.clone(),
        "Passive delete item".to_owned(),
        "plan_implement_review".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut passive = TuiApp::new(root2).unwrap();
    assert!(!passive.owns_workspace());
    passive.backlog_items = vec![created2.clone()];
    open_backlog_detail_tab_for_test(&mut passive, &created2);
    press_backlog_detail_key(&mut passive, KeyCode::Char('d'));
    assert!(passive.confirmation.is_none());
    assert!(
        passive
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI")),
        "passive delete must be rejected: {:?}",
        passive.error_message
    );
    passive.error_message = None;
    press_backlog_detail_key(&mut passive, KeyCode::Char('r'));
    assert!(
        passive
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI")),
        "passive run must be rejected before disk reload: {:?}",
        passive.error_message
    );
    passive.error_message = None;
    press_backlog_detail_key(&mut passive, KeyCode::Char('g'));
    assert!(
        passive
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("Passive TUI")),
        "passive tracker link must be rejected: {:?}",
        passive.error_message
    );
}

#[test]
fn backlog_detail_run_queues_persisted_item_closes_tab_and_opens_started_task() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    // A queued dependency keeps the newly started task waiting without spawning a live harness.
    let waiting_dep = queued_recent_task(&root, "Upstream task", OffsetDateTime::UNIX_EPOCH);
    let created = crate::tui::add_backlog_item(
        &app.state_dir.clone(),
        "Run me from detail tab".to_owned(),
        "plan_implement_review".to_owned(),
        vec![waiting_dep.metadata.id],
        &[],
    )
    .unwrap();
    app.backlog_items = vec![created.clone()];
    open_backlog_detail_tab_for_test(&mut app, &created);

    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!quit);
    assert!(app.backlog_items.is_empty(), "queued item leaves backlog");
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(&tab.kind, MainTabKind::BacklogDetail(detail) if detail.item_id == created.id)),
        "BacklogDetail tab closes or transitions after queueing"
    );
    let active_tab = app
        .tab_by_id(app.active_pane_tab_id().expect("started task tab"))
        .expect("active tab");
    assert!(
        matches!(&active_tab.kind, MainTabKind::Task(run) if run.task_id == created.id)
            || matches!(&active_tab.kind, MainTabKind::ActiveTask(run) if run.task_id == Some(created.id)),
        "expected started task tab for {}, got {:?}",
        created.id,
        active_tab.kind
    );

    // Blocked preparation also removes the item from backlog, closes the detail tab, and opens the Task tab.
    let mut failed_dep = queued_recent_task(&root, "Failed upstream", OffsetDateTime::UNIX_EPOCH);
    set_recent_task_status(&mut failed_dep, TaskStatus::Failed);
    let blocked_item = crate::tui::add_backlog_item(
        &app.state_dir.clone(),
        "Blocked from detail tab".to_owned(),
        "plan_implement_review".to_owned(),
        vec![failed_dep.metadata.id],
        &[],
    )
    .unwrap();
    app.backlog_items = vec![blocked_item.clone()];
    let blocked_tab_id = open_backlog_detail_tab_for_test(&mut app, &blocked_item);
    let quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!quit);
    assert!(app.backlog_items.is_empty(), "blocked item leaves backlog");
    assert!(
        app.tab_by_id(blocked_tab_id).is_none(),
        "BacklogDetail tab closes when preparation blocks"
    );
    let active_tab = app
        .tab_by_id(app.active_pane_tab_id().expect("blocked task tab"))
        .expect("active tab");
    assert!(
        matches!(&active_tab.kind, MainTabKind::Task(run) if run.task_id == blocked_item.id),
        "expected Task tab for blocked item {}, got {:?}",
        blocked_item.id,
        active_tab.kind
    );
}

#[test]
fn backlog_detail_run_key_is_not_swallowed_by_global_refresh() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let item = backlog_detail_test_item(
        uuid::Uuid::new_v4(),
        "Run routing item",
        "Prompt body for run routing.",
    );
    app.backlog_items = vec![item.clone()];
    open_backlog_detail_tab_for_test(&mut app, &item);
    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!quit);
    assert_eq!(
        app.status_message.as_deref(),
        Some("backlog item was already removed"),
        "r must reach the detail tab queue path, not global refresh"
    );
}

#[test]
fn backlog_detail_markdown_link_uses_body_area_and_ignores_header() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let item = backlog_detail_test_item(
        uuid::Uuid::new_v4(),
        "Link item",
        "See [the docs](https://example.com/docs) for details and more text here.",
    );
    app.backlog_items = vec![item.clone()];
    let tab_id = open_backlog_detail_tab_for_test(&mut app, &item);
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
    let buffer = render_to_buffer(&mut app, 120, 30);
    let body = detail_tab_for_test(&app, tab_id)
        .layout
        .body_area
        .expect("body area recorded");
    let row_text = buffer_row_text(&buffer, body.y, body.x, body.width);
    let link_offset = row_text.find("the docs").expect("link text rendered");
    let link_col = UnicodeWidthStr::width(&row_text[..link_offset]);
    let x = body.x + u16::try_from(link_col).expect("link column fits");
    assert!(app.activate_document_link(x, body.y));
    let request = viewer_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("web link request");
    assert_eq!(
        request,
        crate::tui::markdown::navigation::Request::Web("https://example.com/docs".to_owned())
    );
    // Header clicks (above the body) never resolve as document links.
    assert!(!app.activate_document_link(body.x, body.y - 1));

    // In-document #heading links scroll the prompt body to the heading and return focus to Prompt.
    let mut heading_prompt = "Jump to [Target Section](#target-section).\n\n".to_owned();
    for index in 0..25 {
        heading_prompt.push_str(&format!("Filler line {index}.\n\n"));
    }
    heading_prompt.push_str("## Target Section\n\nArrived.");
    let heading_item =
        backlog_detail_test_item(uuid::Uuid::new_v4(), "Heading link item", &heading_prompt);
    app.backlog_items = vec![heading_item.clone()];
    let heading_tab = open_backlog_detail_tab_for_test(&mut app, &heading_item);
    let heading_buffer = render_to_buffer(&mut app, 100, 20);
    let heading_body = detail_tab_for_test(&app, heading_tab)
        .layout
        .body_area
        .expect("heading body area");
    let heading_row = buffer_row_text(
        &heading_buffer,
        heading_body.y,
        heading_body.x,
        heading_body.width,
    );
    let anchor_offset = heading_row
        .find("Target Section")
        .expect("anchor link text rendered");
    let anchor_x = heading_body.x
        + u16::try_from(UnicodeWidthStr::width(&heading_row[..anchor_offset])).unwrap();
    detail_tab_mut_for_test(&mut app, heading_tab).focus = BacklogDetailFocus::Dependencies;
    assert!(app.activate_document_link(anchor_x, heading_body.y));
    assert!(
        detail_tab_for_test(&app, heading_tab).scroll > 0,
        "heading link must scroll to target section"
    );
    assert_eq!(
        detail_tab_for_test(&app, heading_tab).focus,
        BacklogDetailFocus::Prompt
    );

    // Unsafe external URLs with control characters or missing authority slashes are rejected.
    app.open_external_url("https://example.com/\nfoo");
    assert!(app.error_message.is_some());
    app.error_message = None;
    app.open_external_url("https:example.com/path");
    assert!(app.error_message.is_some());
}

#[test]
fn backlog_detail_renders_at_narrow_tiny_and_ascii_sizes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut item = backlog_detail_test_item(
        uuid::Uuid::new_v4(),
        "A reasonably long backlog item title for truncation",
        &(0..30)
            .map(|i| format!("Prompt line {i} that wraps across narrow panes."))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    item.source = Some(crate::connectors::TrackerItemSource {
        connector_id: Some("default".to_owned()),
        provider: crate::connectors::TrackerProvider::GitHub,
        remote_id: "1001".to_owned(),
        remote_key: "42".to_owned(),
        url: "https://github.com/o/r/issues/42".to_owned(),
        original_labels: Vec::new(),
        labels: Vec::new(),
        label_colors: Default::default(),
    });
    app.backlog_items = vec![item.clone()];
    open_backlog_detail_tab_for_test(&mut app, &item);
    let narrow = render_to_text(&mut app, 30, 12);
    assert!(!narrow.is_empty());
    let tiny = render_to_text(&mut app, 18, 8);
    assert!(tiny.contains("Backlog"), "border title preserved:\n{tiny}");
    let ultra_tiny = render_to_text(&mut app, 20, 4);
    assert!(!ultra_tiny.is_empty());

    app.icon_mode = IconMode::Ascii;
    let ascii = render_to_text(&mut app, 100, 30);
    for non_ascii in ['·', '‹', '›', '↗'] {
        assert!(
            !ascii.contains(non_ascii),
            "unexpected {non_ascii:?} in ASCII render:\n{ascii}"
        );
    }
}

#[test]
fn backlog_detail_repaint_and_typing_are_disk_free() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let recent_dep_id = uuid::Uuid::new_v4();
    let active_dep_id = uuid::Uuid::new_v4();
    let backlog_dep_id = uuid::Uuid::new_v4();
    let mut run = dashboard_recent_task(&root, "Disk free dep", TaskStatus::Queued);
    run.metadata.id = recent_dep_id;
    app.recent_tasks = vec![run];
    let active = ActiveTask::queued(
        active_dep_id,
        root.join("active-dep"),
        "plan_implement_review".to_owned(),
        Some("Active disk free dep".to_owned()),
        None,
        HarnessTerminalSize::default(),
        true,
    );
    app.active_tasks.insert(1, active);
    let dep_item = backlog_detail_test_item(backlog_dep_id, "Backlog disk free dep", "Dep prompt.");
    let mut item = backlog_detail_test_item(
        uuid::Uuid::new_v4(),
        "Disk free item",
        "# Disk free item\n\nBody line one for the disk free repaint check.\n\nBody line two.",
    );
    item.depends_on = vec![active_dep_id, recent_dep_id, backlog_dep_id];
    item.labels = vec!["bug".to_owned()];
    item.source = Some(crate::connectors::TrackerItemSource {
        connector_id: Some("default".to_owned()),
        provider: crate::connectors::TrackerProvider::GitHub,
        remote_id: "1001".to_owned(),
        remote_key: "42".to_owned(),
        url: "https://github.com/o/r/issues/42".to_owned(),
        original_labels: vec!["Bug".to_owned()],
        labels: vec!["bug".to_owned()],
        label_colors: BTreeMap::from([("bug".to_owned(), "d73a4a".to_owned())]),
    });
    item.image_attachments = vec![HarnessImageAttachment {
        name: "shot.png".to_owned(),
        path: root.join(".forgra/backlog/attachments/shot.png"),
        mime_type: "image/png".to_owned(),
        width: 800,
        height: 600,
        size_bytes: 12_345,
    }];
    let next = backlog_detail_test_item(uuid::Uuid::new_v4(), "Next item", "Next prompt.");
    app.backlog_items = vec![item.clone(), next, dep_item];
    open_backlog_detail_tab_for_test(&mut app, &item);
    let (tx, _rx) = mpsc::unbounded_channel();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        // Cold render (empty markdown_preview_cache) must perform zero filesystem I/O.
        let _ = render_to_text(&mut app, 120, 40);
        // Warm render + navigation/typing must perform zero filesystem I/O.
        let _ = render_to_text(&mut app, 120, 40);
        for code in [
            KeyCode::Down,
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Tab,
            KeyCode::Down,
            KeyCode::BackTab,
            KeyCode::Char(']'),
            KeyCode::Char('p'),
            KeyCode::Char('['),
            KeyCode::Char('p'),
            KeyCode::End,
            KeyCode::Home,
            KeyCode::Up,
        ] {
            app.handle_backlog_detail_tab_key(KeyEvent::new(code, KeyModifiers::NONE), &tx);
        }
        let _ = render_to_text(&mut app, 120, 40);
    }
}
