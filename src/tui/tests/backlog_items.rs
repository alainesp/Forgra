use super::*;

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
fn opencode_live_subtask_yields_to_final_audit_and_keeps_unknown_sibling_partial() {
    use crate::acp::live_usage::{InvocationKey, LiveSegment};
    use crate::acp::provider::Provider;
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (_, mut first, mut second) = dashboard_subtask_group_tasks(
        &root,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Running,
    );
    let model = "opencode-go/deepseek-v4.1-flash";
    let unknown = crate::artifacts::RequestUsageRecord {
        model_id: Some("opencode-go/unlisted".into()),
        input_tokens: 100,
        reported_turn_usd: Some(0.into()),
        ..Default::default()
    };
    first.metadata.steps[0].usage = unknown.usage();
    first.metadata.steps[0].request_usage = vec![unknown];
    for task in [&mut first, &mut second] {
        task.metadata.steps[0].harness = Some(HarnessKind::OpenCode);
        task.metadata.acp_backed = true;
        record_test_step_executions(&mut task.metadata);
        ArtifactStore::open(&root, task.metadata.id)
            .unwrap()
            .replace_metadata(&task.metadata)
            .unwrap();
    }
    app.refresh_tasks();
    let key = InvocationKey {
        task: second.metadata.id,
        step: "current".into(),
        execution: second.metadata.step_executions[0].sequence,
        invocation: 1,
    };
    let live = app
        .live_acp_usage
        .register_with_provider(key.clone(), Provider::OpenCode, None);
    live.handle.lock().prompts.insert(
        1,
        vec![LiveSegment {
            model_id: Some(model.into()),
            input_chars: 1_600_000,
            ..Default::default()
        }],
    );
    app.refresh_live_costs();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let frame = render_to_text(&mut app, 180, 34);
            assert!(frame.contains("≈$0.12+"), "{frame}");
        }
    }
    let request = crate::artifacts::RequestUsageRecord {
        model_id: Some(model.into()),
        input_tokens: 2_000_000,
        output_tokens: 33_333,
        reported_turn_usd: Some(0.into()),
        ..Default::default()
    };
    let mut audit = dashboard_harness_invocation_audit(
        "current",
        1,
        HarnessInvocationStatus::Completed,
        model,
        request.usage(),
    );
    audit.harness = HarnessKind::OpenCode;
    audit.actual = None;
    audit.request_usage = vec![request];
    ArtifactStore::open(&root, key.task)
        .unwrap()
        .write_harness_invocations("current", &[audit])
        .unwrap();
    app.refresh_tasks();
    app.refresh_live_costs();
    assert!(!app.live_step_costs.contains_key(&key.task));
    let frame = render_to_text(&mut app, 180, 34);
    assert!(frame.contains("~$0.64+"), "{frame}");
}

#[test]
fn tracker_sync_finished_clears_pending_and_reports_totals() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.github_sync_pending = true;

    app.handle_tui_message(TuiMessage::Backlog(TuiBacklogMessage::GitHubSync {
        result: Ok(crate::connectors::ConnectorsSyncReport::from_reports(vec![
            crate::connectors::ConnectorSyncReport {
                connector_id: "linear-main".to_owned(),
                provider: TrackerProvider::Linear,
                enabled: true,
                error: None,
                imported: 2,
                updated: 3,
                removed: 1,
                ignored: 0,
                auto_started: 1,
                auto_start_failed: 0,
                auto_started_tasks: Vec::new(),
                warnings: Vec::new(),
                status: "ok".to_owned(),
            },
        ])),
    }));

    assert!(!app.github_sync_pending);
    assert_eq!(
        app.status_message.as_deref(),
        Some("tracker sync: 2 imported, 3 updated, 1 auto-started, 0 failed")
    );
    assert!(app.github_sync_warning.is_none());
}

#[test]
fn targeted_backlog_refresh_invalidates_pending_async_snapshot() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.project_refresh_pending = Some(ProjectRefreshPending {
        request_id: 11,
        started_at: Instant::now(),
        warned_stale: false,
        invalidated: false,
    });
    let fresh_item = add_backlog_item(
        &root,
        "fresh backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();

    app.refresh_backlog();

    assert!(
        app.project_refresh_pending
            .as_ref()
            .is_some_and(|pending| pending.invalidated)
    );
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![fresh_item.id]
    );

    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::Project {
        request_id: 11,
        result: Box::new(Ok(ProjectRefreshSnapshot {
            explorer_rows: Ok(Vec::new()),
            git_status: Ok(GitStatusSnapshot::default()),
            git_history: Ok(GitHistorySnapshot::default()),
            backlog_items: Ok(Vec::new()),
            claude_skills: vec![],
            skill_names: Ok(Vec::new()),
            worktrees: Ok(WorktreeSnapshot::default()),
            forgra_config: None,
            workflow_target_settings: None,
        })),
    }));

    assert!(app.project_refresh_pending.is_none());
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        vec![fresh_item.id]
    );
}

#[test]
fn audit_codebase_children_finish_quietly_but_summary_shows_findings_dialog() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    let (inventory_id, inventory_dir) =
        write_completed_ask_task(&root, "ask", "Inventory", "# Inventory");
    mark_audit_codebase_task_metadata(&inventory_dir, None, "inventory");
    let task_key =
        seed_active_task_for_finished_task(&mut app, inventory_id, inventory_dir.clone());

    finish_task_ok(
        &mut app,
        task_key,
        inventory_id,
        inventory_dir,
        TaskStatus::Completed,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert!(app.pending_completion_result_dialog().is_none());

    let (audit_id, audit_dir) = write_step_error_task(
        &root,
        "ask",
        TaskStatus::Failed,
        &[("ask", Some("audit child failure"))],
    );
    mark_audit_codebase_task_metadata(&audit_dir, None, "audit");
    let task_key = seed_active_task_for_finished_task(&mut app, audit_id, audit_dir.clone());

    finish_task_ok(&mut app, task_key, audit_id, audit_dir, TaskStatus::Failed);

    assert!(app.step_failure_dialogs.is_empty());
    assert!(app.pending_step_failure_dialog().is_none());

    let (refiner_id, refiner_dir) = write_completed_audit_codebase_prompt_task(
        &root,
        json!({
            "improved_prompt": "Search queue apply state transitions.",
            "rationale": "Queue apply code owns the relevant state transitions."
        }),
    );
    let task_key = seed_active_task_for_finished_task(&mut app, refiner_id, refiner_dir.clone());

    finish_task_ok(
        &mut app,
        task_key,
        refiner_id,
        refiner_dir,
        TaskStatus::Completed,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert!(app.pending_completion_result_dialog().is_none());

    let (summary_id, summary_dir) = write_completed_audit_codebase_summary_task(
        &root,
        json!({
            "summary": "One actionable issue.",
            "findings": [audit_finding_json(
                "Fix queue apply race",
                "high",
                "Queue",
                "Fix the queue apply race and run cargo test.",
            )],
            "gaps": [],
        }),
    );
    let task_key = seed_active_task_for_finished_task(&mut app, summary_id, summary_dir.clone());

    finish_task_ok(
        &mut app,
        task_key,
        summary_id,
        summary_dir,
        TaskStatus::Completed,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(
        app.audit_findings_dialogs[0].findings[0].finding.title,
        "Fix queue apply race"
    );
    assert!(app.step_failure_dialogs.is_empty());
}

#[test]
fn modal_reveal_override_persists_until_dialog_backlog_is_empty() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft survives".to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    let (task_id, _) = write_step_error_task(
        &root,
        "queued failure",
        TaskStatus::Failed,
        &[("implement", Some("queued failure"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(task_id);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.modal_dialog_reveal_override);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Apply this?"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(app.modal_dialog_reveal_override);
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("queued failure"), "{text}");
    assert_eq!(app.composer.prompt, "draft survives");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_step_failure_dialog().is_none());
    assert!(!app.modal_dialog_reveal_override);
}

#[test]
fn backlog_slash_bare_opens_panel_from_any_mode() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/backlog".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.side_panel_visible);
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert_eq!(app.focus_pane, FocusPane::Side);
    assert_eq!(app.composer.prompt, "");
    assert!(app.backlog_items.is_empty());
}

#[test]
fn backlog_slash_adds_task_with_literal_add_and_dependencies() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.workflow_id = "ask".to_owned();
    let dependency = uuid::Uuid::new_v4();
    app.composer.prompt = format!("/backlog --depends-on {dependency} add this task");

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert_eq!(app.backlog_items.len(), 1);
    let item = &app.backlog_items[0];
    assert_eq!(item.title, "add this task");
    assert_eq!(item.prompt, "add this task");
    assert_eq!(item.workflow_id, "ask");
    assert_eq!(item.depends_on, [dependency]);
    assert_eq!(load_backlog_items(&root).unwrap(), app.backlog_items);
}

#[test]
fn backlog_slash_rejects_add_from_interactive_mode() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/backlog add later".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/backlog add is only available in workflow mode")
    );
    assert!(app.backlog_items.is_empty());
    assert_eq!(app.composer.prompt, "/backlog add later");
}

#[test]
fn backlog_slash_image_only_add_persists_image_and_reveals_panel() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.workflow_id = "ask".to_owned();
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();
    app.composer.prompt = "/backlog".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert!(app.composer.image_attachments.is_empty());
    assert_eq!(app.backlog_items.len(), 1);
    let item = &app.backlog_items[0];
    let expected_prompt = PromptCatalog::load_from_owner(&root)
        .unwrap()
        .render("tui.image_only_fallback", None, &PromptValues::new())
        .unwrap();
    assert_eq!(item.prompt, expected_prompt);
    assert_eq!(item.image_attachments.len(), 1);
    assert!(item.image_attachments[0].path.is_file());
    let attachment_path = item.image_attachments[0].path.as_str().replace('\\', "/");
    assert!(attachment_path.contains(".forgra/backlog/attachments"));
}

#[test]
fn backlog_panel_renders_rows_and_action_hits() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "Render backlog row".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 80;
    app.icon_mode = IconMode::Unicode;
    let github = GitHubBacklogSource {
        repo: GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 123,
        issue_number: 45,
        issue_url: "https://github.com/owner/repo/issues/45".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        synced_at: OffsetDateTime::now_utc(),
    };
    let source = TrackerItemSource::from_github_backlog_source(None, &github);
    app.backlog_items[0].source = Some(source);
    app.backlog_items[0].github = Some(github);
    app.backlog_items[0].labels = vec!["ui".to_owned(), "needs-review".to_owned()];
    app.backlog_items[0].image_attachments = vec![
        HarnessImageAttachment {
            name: "one.png".to_owned(),
            path: Utf8PathBuf::from("attachments/one.png"),
            mime_type: "image/png".to_owned(),
            width: 2,
            height: 1,
            size_bytes: 8,
        },
        HarnessImageAttachment {
            name: "two.png".to_owned(),
            path: Utf8PathBuf::from("attachments/two.png"),
            mime_type: "image/png".to_owned(),
            width: 2,
            height: 1,
            size_bytes: 8,
        },
    ];
    app.reveal_side_panel(SidePanel::Backlog);

    let buffer = render_to_buffer(&mut app, 140, 20);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Backlog"));
    assert!(text.contains("Render backlog row"));
    assert!(text.contains("▶ Run"));
    assert!(text.contains("ask"));
    assert!(text.contains("gh#45"));
    assert!(text.contains("#ui"));
    assert!(text.contains("#needs-review"));
    assert!(text.contains("img:2"));
    assert!(!text.contains("triage"));
    assert_eq!(app.layout.backlog_row_hits.len(), 2);
    assert_eq!(app.layout.backlog_action_hits.len(), 1);
    let mut row_hits = app.layout.backlog_row_hits.clone();
    row_hits.sort_by_key(|hit| hit.y);
    assert_eq!(row_hits[0].index, 0);
    assert_eq!(row_hits[1].index, 0);
    assert_eq!(row_hits[1].y, row_hits[0].y + 1);
    let action_hit = app.layout.backlog_action_hits[0];
    assert_eq!(action_hit.index, 0);
    assert_eq!(action_hit.y, row_hits[1].y);
    assert_eq!(
        action_hit.x_end - action_hit.x_start + 1,
        UnicodeWidthStr::width("▶ Run") as u16
    );
    let panel = app.layout.side_panel.unwrap();
    let title_row = buffer_row_text(
        &buffer,
        row_hits[0].y,
        panel.x.saturating_add(1),
        panel.width.saturating_sub(2),
    );
    assert!(title_row.contains("Render backlog row"));
    assert!(!title_row.contains("▶ Run"));
}

#[test]
fn backlog_panel_renders_separator_between_items_without_hit_target() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "First backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    add_backlog_item(
        &root,
        "Second backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 60;
    app.reveal_side_panel(SidePanel::Backlog);

    let buffer = render_to_buffer(&mut app, 120, 20);
    let panel = app.layout.side_panel.unwrap();
    let inner_x = panel.x.saturating_add(1);
    let inner_width = panel.width.saturating_sub(2);
    let mut first_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 0)
        .cloned()
        .collect::<Vec<_>>();
    let mut second_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 1)
        .cloned()
        .collect::<Vec<_>>();
    first_hits.sort_by_key(|hit| hit.y);
    second_hits.sort_by_key(|hit| hit.y);

    assert_eq!(first_hits.len(), 2);
    assert_eq!(second_hits.len(), 2);
    assert_eq!(first_hits[1].y, first_hits[0].y + 1);
    let separator_y = first_hits[1].y + 1;
    assert_eq!(second_hits[0].y, separator_y + 1);
    assert!(
        !app.layout
            .backlog_row_hits
            .iter()
            .any(|hit| hit.y == separator_y)
    );
    assert!(
        buffer_row_text(&buffer, separator_y, inner_x, inner_width)
            .trim()
            .is_empty()
    );
    assert_eq!(app.layout.backlog_action_hits.len(), 2);
}

#[test]
fn backlog_panel_mouse_clicks_open_details_and_queue_only_run_action() {
    let (_temp, root) = temp_git_root();
    add_backlog_item(
        &root,
        "First selectable item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    add_backlog_item(
        &root,
        "Second selectable item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.side_panel_width = 70;
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_buffer(&mut app, 130, 20);
    let newest_id = app.backlog_items[0].id;
    let older_id = app.backlog_items[1].id;

    let panel = app.layout.side_panel.unwrap();
    let content_x = panel.x.saturating_add(1);
    let mut older_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 1)
        .cloned()
        .collect::<Vec<_>>();
    older_hits.sort_by_key(|hit| hit.y);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        content_x,
        older_hits[0].y,
    ));
    assert_eq!(app.backlog_selected_line, 1);
    assert!(app.active_tasks.is_empty());
    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert!(app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.item_id == older_id
    ));

    let mut newest_hits = app
        .layout
        .backlog_row_hits
        .iter()
        .filter(|hit| hit.index == 0)
        .cloned()
        .collect::<Vec<_>>();
    newest_hits.sort_by_key(|hit| hit.y);
    let newest_action = app
        .layout
        .backlog_action_hits
        .iter()
        .find(|hit| hit.index == 0)
        .copied()
        .unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        newest_action.x_end + 3,
        newest_hits[1].y,
    ));
    assert_eq!(app.backlog_selected_line, 0);
    assert!(app.active_tasks.is_empty());
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.item_id == newest_id
    ));

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            newest_action.x_start,
            newest_action.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.error_message.is_none());
    assert!(app.confirmation.is_none());
    assert_eq!(app.active_tasks.len(), 1);
    assert_eq!(app.backlog_items.len(), 1);
}

#[test]
fn backlog_panel_clicking_same_item_reuses_detail_tab() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "Reusable detail item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 70;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_buffer(&mut app, 130, 20);
    let item_id = app.backlog_items[0].id;
    let row = app
        .layout
        .backlog_row_hits
        .iter()
        .find(|hit| hit.index == 0)
        .cloned()
        .unwrap();
    let panel = app.layout.side_panel.unwrap();
    let content_x = panel.x.saturating_add(1);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        content_x,
        row.y,
    ));
    let first_tab_id = app.tabs[app.active_tab].id;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        content_x,
        row.y,
    ));

    assert_eq!(app.tabs[app.active_tab].id, first_tab_id);
    assert_eq!(
        app.tabs
            .iter()
            .filter(|tab| matches!(&tab.kind, MainTabKind::BacklogDetail(detail) if detail.item_id == item_id))
            .count(),
        1
    );
}

#[test]
fn backlog_keyboard_o_opens_details_and_enter_still_queues() {
    let (_temp, root) = temp_git_root();
    add_backlog_item(
        &root,
        "Keyboard backlog item".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_buffer(&mut app, 120, 18);
    let item_id = app.backlog_items[0].id;

    app.handle_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.active_side_panel, SidePanel::Backlog);
    assert!(app.side_panel_visible);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.item_id == item_id
    ));
    assert!(app.confirmation.is_none());

    app.focus_pane = FocusPane::Side;
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(
        app.active_tasks
            .values()
            .any(|active| active.task_id == Some(item_id))
    );
}

#[test]
fn backlog_detail_tab_renders_readable_fields_and_raw_json() {
    let (_temp, root) = temp_root();
    let item = add_backlog_item(
        &root,
        "Detailed backlog task\n\nDetailed prompt body".to_owned(),
        "plan_implement_review".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let dependency = uuid::Uuid::new_v4();
    let mut app = test_app(root);
    let detail_item = &mut app.backlog_items[0];
    detail_item.id = item.id;
    detail_item.created_at = OffsetDateTime::UNIX_EPOCH;
    detail_item.depends_on = vec![dependency];
    detail_item.labels = vec!["ui".to_owned(), "needs-review".to_owned()];
    detail_item.source = Some(TrackerItemSource {
        connector_id: Some("linear-main".to_owned()),
        provider: TrackerProvider::Linear,
        remote_id: "remote-7".to_owned(),
        remote_key: "ENG-7".to_owned(),
        url: "https://linear.example/ENG-7".to_owned(),
        original_labels: vec!["Team UI".to_owned()],
        labels: vec!["team-ui".to_owned()],
    });
    detail_item.github = Some(GitHubBacklogSource {
        repo: GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 123,
        issue_number: 45,
        issue_url: "https://github.com/owner/repo/issues/45".to_owned(),
        original_labels: vec!["forgra".to_owned()],
        synced_at: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(3),
    });
    detail_item.image_attachments = vec![HarnessImageAttachment {
        name: "shot.png".to_owned(),
        path: Utf8PathBuf::from("backlog/attachments/shot.png"),
        mime_type: "image/png".to_owned(),
        width: 640,
        height: 480,
        size_bytes: 12_345,
    }];

    app.open_selected_backlog_detail();
    let buffer = render_to_buffer(&mut app, 180, 120);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Detailed backlog task"));
    assert!(text.contains(&item.id.to_string()));
    assert!(text.contains("created: 1970-01-01T00:00:00"));
    assert!(text.contains("workflow: plan_implement_review"));
    assert!(text.contains(&dependency.to_string()));
    assert!(text.contains("#ui"));
    assert!(text.contains("#needs-review"));
    assert!(text.contains("Detailed prompt body"));
    assert!(text.contains("tracker: lin ENG-7"));
    assert!(text.contains("github repo: owner/repo"));
    assert!(text.contains("shot.png"));
    assert!(text.contains("Raw JSON"));
    assert!(text.contains("\"title\": \"Detailed backlog task\""));
    assert!(text.contains("\"workflow_id\": \"plan_implement_review\""));
}

#[test]
fn backlog_detail_tab_wraps_long_prompt_at_narrow_width() {
    let (_temp, root) = temp_root();
    let tail = "wrapped prompt tail sentinel";
    let prompt = format!(
        "Backlog detail wrapping smoke. {} {tail}",
        "long prompt words ".repeat(6)
    );
    add_backlog_item(&root, prompt, "ask".to_owned(), Vec::new(), &[]).unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 18;

    app.open_selected_backlog_detail();
    let text = render_to_text(&mut app, 72, 40);

    assert!(text.contains(tail), "{text}");
}

#[test]
fn backlog_detail_tab_end_scroll_counts_wrapped_visual_rows() {
    let (_temp, root) = temp_root();
    let tail = "wrapped-end-scroll-sentinel";
    let prompt = "wrapped backlog prompt ".repeat(260);
    add_backlog_item(&root, prompt, "ask".to_owned(), Vec::new(), &[]).unwrap();
    let mut app = test_app(root);
    app.backlog_items[0].github = Some(GitHubBacklogSource {
        repo: GitHubRepo::parse("owner/repo").unwrap(),
        issue_id: 999,
        issue_number: 999,
        issue_url: format!("https://example.test/{tail}"),
        original_labels: vec![tail.to_owned()],
        synced_at: OffsetDateTime::UNIX_EPOCH,
    });
    app.side_panel_width = 18;

    app.open_selected_backlog_detail();
    render_to_buffer(&mut app, 72, 24);
    app.handle_backlog_detail_tab_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    for _ in 0..24 {
        app.handle_backlog_detail_tab_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    }
    let text = render_to_text(&mut app, 72, 24);
    let scroll = match active_tab_kind(&app) {
        Some(MainTabKind::BacklogDetail(tab)) => tab.scroll,
        _ => 0,
    };

    assert!(scroll > 100, "scroll={scroll}");
    assert!(text.contains(tail), "{text}");
}

#[test]
fn backlog_detail_tab_title_truncates_only_visible_label_title() {
    let (_temp, root) = temp_root();
    let hidden_tail = "hidden backlog label tail";
    let long_title = format!(
        "Backlog detail title with wide chars 漢字 and enough text to exceed sixty columns {hidden_tail}"
    );
    let item =
        add_backlog_item(&root, long_title.clone(), "ask".to_owned(), Vec::new(), &[]).unwrap();
    let mut app = test_app(root);

    app.open_selected_backlog_detail();
    let title = app.tab_title(&app.tabs[app.active_tab]);
    assert!(title.starts_with("Backlog: "));
    let title_portion = title.strip_prefix("Backlog: ").unwrap();
    assert_eq!(UnicodeWidthStr::width(title_portion), 60);
    assert!(title_portion.contains('…'));
    assert!(!title.contains(hidden_tail));

    let detail_text = render_to_text(&mut app, 220, 120);
    assert!(detail_text.contains("Backlog detail title with wide chars"));
    assert!(detail_text.contains(hidden_tail));
    assert!(detail_text.contains("\"title\":"));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab))
            if tab.item_id == item.id && tab.title == long_title
    ));

    app.backlog_items.clear();
    let fallback_title = app.tab_title(&app.tabs[app.active_tab]);
    assert_eq!(fallback_title, title);
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::BacklogDetail(tab)) if tab.title == long_title
    ));
}

#[test]
fn backlog_panel_narrow_width_truncates_without_wrapping() {
    let (_temp, root) = temp_root();
    add_backlog_item(
        &root,
        "Extremely long backlog title that must stay on the title row only".to_owned(),
        "very_long_workflow_identifier".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.side_panel_width = 18;
    app.reveal_side_panel(SidePanel::Backlog);

    let buffer = render_to_buffer(&mut app, 60, 12);
    let text = buffer_to_text(&buffer);
    let panel = app.layout.side_panel.unwrap();
    let inner_x = panel.x.saturating_add(1);
    let inner_width = panel.width.saturating_sub(2);
    let mut row_hits = app.layout.backlog_row_hits.clone();
    row_hits.sort_by_key(|hit| hit.y);

    assert_eq!(row_hits.len(), 2);
    let title_row = buffer_row_text(&buffer, row_hits[0].y, inner_x, inner_width);
    let metadata_row = buffer_row_text(&buffer, row_hits[1].y, inner_x, inner_width);
    assert_eq!(
        UnicodeWidthStr::width(title_row.as_str()),
        inner_width as usize
    );
    assert_eq!(
        UnicodeWidthStr::width(metadata_row.as_str()),
        inner_width as usize
    );
    assert!(title_row.contains('…'));
    assert!(metadata_row.contains("Run"));
    assert!(!text.contains("title row only"));
}

#[test]
fn backlog_enter_queues_with_current_target_options_and_removes_item() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Answer");
    let item = add_backlog_item(
        &root,
        "Queued backlog task".to_owned(),
        "ask".to_owned(),
        vec![dependency],
        &[composer_png_attachment("image.png", 2, 1, 8)],
    )
    .unwrap();
    let backlog_attachment_path = item.image_attachments[0].path.clone();
    crate::harness_config::update_review_minimum(
        &root,
        crate::workflows::types::ReviewMinimum::High,
    )
    .unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    render_to_text(&mut app, 120, 24);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());

    assert!(app.error_message.is_none());
    assert!(app.backlog_items.is_empty());
    assert!(!backlog_attachment_path.exists());
    assert!(load_backlog_items(&root).unwrap().is_empty());
    assert_eq!(app.active_tasks.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert!(active.tab_id.is_none());
    assert!(active.detached);
    let metadata = read_active_task_metadata(active);
    assert_eq!(metadata.workflow_id, "ask");
    assert_eq!(metadata.depends_on, [dependency]);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(
        crate::task_options::review_minimum(&metadata),
        crate::workflows::types::ReviewMinimum::High
    );
    assert_eq!(input.user_prompt, "Queued backlog task");
    assert_same_path(&input.target, &root);
    assert_eq!(input.image_attachments.len(), 1);
    let path = input.image_attachments[0].path.as_str();
    assert!(path.starts_with("attachments/image-01-sha256-"));
    assert!(
        active
            .task_dir
            .as_ref()
            .unwrap()
            .join(input.image_attachments[0].path.as_str())
            .is_file()
    );
}

#[test]
fn backlog_launch_reloads_persisted_item_before_confirmation_and_queueing() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Answer");
    let image = composer_png_attachment("persisted.png", 2, 1, 4);
    let item = add_backlog_item(
        &root,
        "Stale in-memory prompt".to_owned(),
        "missing_workflow".to_owned(),
        Vec::new(),
        &[image],
    )
    .unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);
    assert_eq!(app.backlog_items[0].workflow_id, "missing_workflow");
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.title = "Persisted title".to_owned();
    metadata.prompt = "Persisted prompt".to_owned();
    metadata.workflow_id = "ask".to_owned();
    metadata.input.as_mut().unwrap().user_prompt = "Persisted prompt".to_owned();
    metadata.depends_on = vec![dependency];
    metadata.labels = vec!["persisted-label".to_owned()];
    store.replace_metadata(&metadata).unwrap();

    app.queue_selected_backlog_item(&app_tx);

    assert!(app.confirmation.is_none());
    assert!(app.error_message.is_none());
    assert!(app.backlog_items.is_empty());
    let active = app.active_tasks.values().next().unwrap();
    let queued_metadata = read_active_task_metadata(active);
    assert_eq!(queued_metadata.workflow_id, "ask");
    assert_eq!(queued_metadata.prompt, "Persisted prompt");
    assert_eq!(queued_metadata.depends_on, [dependency]);
    assert_eq!(queued_metadata.labels, ["persisted-label"]);
    assert!(queued_metadata.graph.is_some());
    assert!(!queued_metadata.steps.is_empty());
    assert!(
        queued_metadata
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Pending)
    );
    let runtime_options = queued_metadata.runtime_options.as_ref().unwrap();
    assert_eq!(runtime_options.depends_on(), &[dependency]);
    assert_eq!(runtime_options.labels(), &["persisted-label".to_owned()]);
    let input = queued_metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "Persisted prompt");
    assert_eq!(input.image_attachments.len(), 1);
    let digest = crate::trust_store::sha256_hex(&[137, 80, 78, 71]);
    let expected = format!("attachments/image-01-sha256-{digest}.png");
    assert_eq!(input.image_attachments[0].path.as_str(), expected);
    let copied_image = active
        .task_dir
        .as_ref()
        .unwrap()
        .join(input.image_attachments[0].path.as_str());
    assert_eq!(fs::read(copied_image).unwrap(), [137, 80, 78, 71]);

    let manifest_value: serde_json::Value = read_json(
        super::super::scheduler::tui_launch_manifest_path(active.task_dir.as_ref().unwrap()),
    )
    .unwrap();
    assert_eq!(manifest_value["operation"], "start");
    assert_eq!(manifest_value["workflow_id"], "ask");
    assert_eq!(
        manifest_value["input"]["image_attachments"][0]["path"],
        expected
    );
    assert_eq!(
        manifest_value["options"]["labels"],
        json!(["persisted-label"])
    );
    assert_eq!(manifest_value["options"]["depends_on"], json!([dependency]));
}

#[test]
fn backlog_run_recovers_stopped_graphless_workflow_record() {
    let (_temp, root) = temp_git_root();
    let item = add_backlog_item(
        &root,
        "Recover stranded backlog task".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::Stopped;
    metadata.graph = None;
    metadata.steps.clear();
    metadata.step_executions.clear();
    store.replace_metadata(&metadata).unwrap();

    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);

    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [item.id]
    );

    app.queue_selected_backlog_item(&app_tx);

    assert!(app.error_message.is_none());
    assert!(app.backlog_items.is_empty());
    let active = app.active_tasks.values().next().unwrap();
    let queued_metadata = read_active_task_metadata(active);
    assert_eq!(queued_metadata.id, item.id);
    assert_eq!(queued_metadata.status, TaskStatus::Queued);
    assert!(queued_metadata.graph.is_some());
    assert!(!queued_metadata.steps.is_empty());
    assert!(
        queued_metadata
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Pending)
    );

    let manifest_value: serde_json::Value = read_json(
        super::super::scheduler::tui_launch_manifest_path(active.task_dir.as_ref().unwrap()),
    )
    .unwrap();
    assert_eq!(manifest_value["operation"], "start");
    assert_eq!(manifest_value["workflow_id"], "ask");
}

#[test]
fn backlog_run_attachment_failure_preserves_stopped_graphless_record() {
    let (_temp, root) = temp_git_root();
    let image = composer_png_attachment("missing.png", 2, 1, 4);
    let item = add_backlog_item(
        &root,
        "Recover with missing image".to_owned(),
        "ask".to_owned(),
        Vec::new(),
        &[image],
    )
    .unwrap();
    fs::remove_file(&item.image_attachments[0].path).unwrap();
    let store = ArtifactStore::find_from(&root, item.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::Stopped;
    metadata.graph = None;
    metadata.steps.clear();
    metadata.step_executions.clear();
    store.replace_metadata(&metadata).unwrap();

    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.reveal_side_panel(SidePanel::Backlog);

    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [item.id]
    );

    app.queue_selected_backlog_item(&app_tx);

    assert!(app.error_message.is_some());
    assert!(app.active_tasks.is_empty());
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [item.id]
    );
    let preserved = store.read_metadata().unwrap();
    assert_eq!(preserved.status, TaskStatus::Stopped);
    assert!(preserved.graph.is_none());
    assert!(preserved.steps.is_empty());
    assert!(preserved.step_executions.is_empty());
    assert!(!super::super::scheduler::tui_launch_manifest_path(store.root()).exists());
}

#[tokio::test(flavor = "current_thread")]
async fn backlog_queue_failure_keeps_item() {
    let (_temp, root) = temp_git_root();
    add_backlog_item(
        &root,
        "Missing workflow task".to_owned(),
        "missing_workflow".to_owned(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());

    app.queue_selected_backlog_item(&app_tx);
    assert!(app.confirmation.is_none());

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("missing_workflow"))
    );
    assert_eq!(app.backlog_items.len(), 1);
    assert_eq!(load_backlog_items(&root).unwrap().len(), 1);
    assert!(app.active_tasks.is_empty());
}

#[test]
fn feature_suggestions_modal_adds_multiple_backlog_items_without_closing() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.workflow_id = "ask".to_owned();
    app.feature_suggestions_dialogs
        .push_back(FeatureSuggestionsDialog {
            task_id: uuid::Uuid::new_v4(),
            features: vec![
                feature_suggestion_item(
                    "Improve diff review",
                    "Makes review handoff faster.",
                    90,
                    "Common in Git clients.",
                ),
                feature_suggestion_item(
                    "Backlog templates",
                    "Reduces repeated task entry.",
                    60,
                    "Common in backlog tools.",
                ),
            ],
            filter: FeatureSuggestionFilter::All,
            selected: 0,
            scroll: 0,
        });
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("Feature Suggestions"));
    assert!(text.contains("[#01] [090] [local] Improve diff review"));
    assert!(text.contains("Makes review handoff faster."));
    assert!(text.contains("[ Add ]"));
    assert_eq!(app.layout.feature_suggestion_add_hits.len(), 2);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.backlog_items.len(), 1);
    assert!(app.feature_suggestions_dialogs.front().unwrap().features[0].added);
    assert!(app.pending_feature_suggestions_dialog().is_some());
    assert_eq!(app.backlog_items[0].workflow_id, "ask");
    assert_eq!(
        app.backlog_items[0].prompt,
        "Improve diff review\n\nMakes review handoff faster."
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.backlog_items.len(), 1, "added rows are disabled");

    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("[ Added ]"));
    let second_add = feature_suggestion_add_hit(&app, 1);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        second_add.area.x,
        second_add.area.y,
    ));

    assert_eq!(
        app.backlog_items.len(),
        2,
        "error={:?} status={:?} added={:?}",
        app.error_message,
        app.status_message,
        app.feature_suggestions_dialogs[0]
            .features
            .iter()
            .map(|item| item.added)
            .collect::<Vec<_>>()
    );
    assert!(app.feature_suggestions_dialogs.front().unwrap().features[1].added);
    assert!(app.pending_feature_suggestions_dialog().is_some());
    assert_eq!(
        load_backlog_items(&root)
            .unwrap()
            .into_iter()
            .map(|item| item.prompt)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "Improve diff review\n\nMakes review handoff faster.".to_owned(),
            "Backlog templates\n\nReduces repeated task entry.".to_owned(),
        ])
    );
}

#[test]
fn feature_suggestions_add_all_confirms_and_processes_only_visible_unadded_cards() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.workflow_id = "ask".to_owned();
    app.feature_suggestions_dialogs
        .push_back(FeatureSuggestionsDialog {
            task_id: uuid::Uuid::new_v4(),
            features: vec![
                feature_suggestion_item("Visible one", "First rationale.", 90, "Local"),
                feature_suggestion_item("Visible two", "Second rationale.", 80, "Local"),
            ],
            filter: FeatureSuggestionFilter::All,
            selected: 0,
            scroll: 0,
        });
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 120, 24);
    assert!(text.contains("[a] Add All"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.confirmation
            .as_ref()
            .unwrap()
            .0
            .contains("all 2 visible")
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.backlog_items.len(),
        2,
        "error={:?} status={:?} added={:?}",
        app.error_message,
        app.status_message,
        app.feature_suggestions_dialogs[0]
            .features
            .iter()
            .map(|item| item.added)
            .collect::<Vec<_>>()
    );
    assert!(
        app.feature_suggestions_dialogs[0]
            .features
            .iter()
            .all(|item| item.added)
    );
    app.add_all_visible_feature_suggestions(app.feature_suggestions_dialogs[0].task_id, &app_tx)
        .unwrap();
    assert_eq!(
        app.backlog_items.len(),
        2,
        "batch action must be idempotent"
    );
}

#[test]
fn audit_findings_modal_creates_backlog_fix_and_disables_duplicate_clicks() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let summary_task_id = uuid::Uuid::new_v4();
    app.audit_findings_dialogs.push_back(AuditFindingsDialog {
        summary_task_id,
        target: root.clone(),
        workflow_id: "ask".to_owned(),
        options: TaskOptions::with_step_harness_overrides([(
            "ask".to_owned(),
            StepHarnessOverride {
                model: Some("gpt-fix".to_owned()),
                ..StepHarnessOverride::default()
            },
        )]),
        summary: "Audit found queue risk.".to_owned(),
        empty_message: None,
        min_severity: None,
        findings: vec![audit_finding_item(
            "Fix queue apply race",
            "high",
            "Queue",
            "Fix the queue apply race and run cargo test.",
        )],
        gaps: Vec::new(),
        filter: AuditCardFilter::Actionable,
        selected: 0,
        selected_action: AuditFindingAction::Backlog,
        scroll: 0,
    });
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 130, 28);
    assert!(text.contains("Audit Results: 1 finding, 0 gaps"), "{text}");
    assert!(text.contains("[high] Fix queue apply race"), "{text}");
    assert!(text.contains("Summary: Audit found queue risk."), "{text}");
    assert!(text.contains("[ Backlog ]"), "{text}");
    assert!(text.contains("[ Enqueue ]"), "{text}");
    assert!(!text.contains("[ Fix ]"), "{text}");
    assert!(!text.contains("Audit Finding Fix"), "{text}");
    let backlog_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Backlog);
    let enqueue_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Enqueue);
    assert!(backlog_hit.enabled);
    assert!(enqueue_hit.enabled);

    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.audit_findings_dialogs[0].selected_action,
        AuditFindingAction::Enqueue
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.audit_findings_dialogs[0].selected_action,
        AuditFindingAction::Backlog
    );

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        backlog_hit.area.x,
        backlog_hit.area.y,
    ));

    assert_eq!(app.backlog_items.len(), 1);
    assert_eq!(app.backlog_items[0].workflow_id, "ask");
    assert_eq!(app.backlog_items[0].depends_on, vec![summary_task_id]);
    assert_eq!(
        app.backlog_items[0].prompt,
        "Fix the queue apply race and run cargo test."
    );
    assert!(matches!(
        app.audit_findings_dialogs[0].findings[0].created,
        Some(AuditFindingCreatedTask::Backlog(id)) if id == app.backlog_items[0].id
    ));
    let loaded_items = load_backlog_items(&root).unwrap();
    assert_eq!(loaded_items, app.backlog_items);
    let restarted = test_app(root.clone());
    assert_eq!(restarted.backlog_items, loaded_items);
    let after = render_to_text(&mut app, 130, 28);
    assert!(after.contains("[ Backlog ]"), "{after}");
    assert!(!after.contains("[ Enqueue ]"), "{after}");
    let disabled_hit = audit_finding_action_hit(&app, 0, AuditFindingAction::Backlog);
    assert!(!disabled_hit.enabled);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        disabled_hit.area.x,
        disabled_hit.area.y,
    ));
    assert_eq!(app.backlog_items.len(), 1);
    assert!(app.pending_audit_findings_dialog().is_some());
}

#[test]
fn audit_findings_batch_backlog_confirms_and_skips_already_created_cards() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let summary_task_id = uuid::Uuid::new_v4();
    app.audit_findings_dialogs.push_back(AuditFindingsDialog {
        summary_task_id,
        target: root,
        workflow_id: "ask".to_owned(),
        options: TaskOptions::default(),
        summary: "Two findings.".to_owned(),
        empty_message: None,
        min_severity: None,
        findings: vec![
            audit_finding_item("First", "high", "Queue", "Fix first."),
            audit_finding_item("Second", "medium", "TUI", "Fix second."),
        ],
        gaps: Vec::new(),
        filter: AuditCardFilter::Actionable,
        selected: 0,
        selected_action: AuditFindingAction::Backlog,
        scroll: 0,
    });
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 140, 30);
    assert!(text.contains("[b] Backlog All"), "{text}");
    let rows = &app.layout.audit_finding_row_hits;
    assert_eq!(rows.len(), 2, "{text}");
    assert_eq!((rows[0].index, rows[1].index), (0, 1));
    assert!(rows[0].area.bottom() <= rows[1].area.y);
    let second = rows[1].area;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        second.x,
        second.y,
    ));
    assert_eq!(app.audit_findings_dialogs[0].selected, 1);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.confirmation
            .as_ref()
            .unwrap()
            .0
            .contains("all 2 visible")
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(app.backlog_items.len(), 2);
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|item| item.created.is_some())
    );

    app.run_visible_audit_findings_batch(summary_task_id, AuditFindingAction::Backlog, &app_tx)
        .unwrap();
    assert_eq!(
        app.backlog_items.len(),
        2,
        "batch action must be idempotent"
    );
}

#[test]
fn audit_codebase_summary_backlog_action_creates_all_findings_and_keeps_dialog_visible() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "Two actionable issues.",
            "findings": [
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling.")
            ]
        }),
        AuditFindingsAction::Backlog,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(app.backlog_items.len(), 2);
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.prompt.clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "Fix the queue apply race.".to_owned(),
            "Improve retry status handling.".to_owned()
        ])
    );
    assert!(
        app.backlog_items
            .iter()
            .all(|item| item.workflow_id == "plan_implement_review"
                && item.depends_on == vec![summary_task_id])
    );
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|finding| matches!(finding.created, Some(AuditFindingCreatedTask::Backlog(_))))
    );
    assert!(app.pending_audit_findings_dialog().is_some());
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; created 2 backlog items")
    );
    let loaded_items = load_backlog_items(&root).unwrap();
    assert_eq!(loaded_items, app.backlog_items);

    let expected_items = app.backlog_items.clone();
    drop(app);

    let restarted = test_app(root.clone());
    assert_eq!(restarted.backlog_items, expected_items);
}

#[test]
fn audit_codebase_summary_min_severity_preserves_dialog_findings() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (summary_task_id, summary_dir) =
        write_completed_audit_codebase_summary_task_with_action_and_min_severity(
            &root,
            json!({
                "summary": "Mixed severity issues.",
                "findings": [
                    audit_finding_json("Low issue", "low", "Queue", "Do not include low."),
                    audit_finding_json("Medium issue", "medium", "Queue", "Do not include medium."),
                    audit_finding_json("High issue", "high", "Queue", "Fix high issue."),
                    audit_finding_json("Critical issue", "critical", "TUI", "Fix critical issue."),
                    audit_finding_json("Blocker issue", "critical", "Git", "Fix blocker issue."),
                    audit_finding_json("Unknown issue", "low", "Git", "Do not include unknown.")
                ]
            }),
            AuditFindingsAction::Dialog,
            Some(AuditSeverity::High),
        );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .map(|item| item.finding.title.clone())
            .collect::<Vec<_>>(),
        vec![
            "Low issue".to_owned(),
            "Medium issue".to_owned(),
            "High issue".to_owned(),
            "Critical issue".to_owned(),
            "Blocker issue".to_owned(),
            "Unknown issue".to_owned()
        ]
    );
    assert_eq!(
        app.audit_findings_dialogs[0].min_severity,
        Some(AuditSeverity::High)
    );
    assert!(app.backlog_items.is_empty());
    assert!(app.active_tasks.is_empty());
    assert_eq!(app.status_message.as_deref(), Some("audit findings ready"));
    show_dashboard_for_modal(&mut app);
    render_to_buffer(&mut app, 130, 28);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.confirmation
            .as_ref()
            .is_some_and(|(message, _)| message.contains("all 3 visible"))
    );
}

#[test]
fn audit_codebase_summary_backlog_action_uses_min_severity_filter() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    let (summary_task_id, summary_dir) =
        write_completed_audit_codebase_summary_task_with_action_and_min_severity(
            &root,
            json!({
                "summary": "Mixed severity issues.",
                "findings": [
                    audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                    audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling."),
                    audit_finding_json("Fix release blocker", "critical", "Git", "Fix the release blocker."),
                    audit_finding_json("Unknown severity", "low", "Git", "Do not include unknown.")
                ]
            }),
            AuditFindingsAction::Backlog,
            Some(AuditSeverity::High),
        );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(app.audit_findings_dialogs[0].findings.len(), 4);
    assert_eq!(
        app.backlog_items
            .iter()
            .map(|item| item.prompt.clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "Fix the queue apply race.".to_owned(),
            "Fix the release blocker.".to_owned()
        ])
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; created 2 backlog items")
    );
}

#[test]
fn audit_codebase_summary_queue_now_action_uses_min_severity_filter() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let (summary_task_id, summary_dir) =
        write_completed_audit_codebase_summary_task_with_action_and_min_severity(
            &root,
            json!({
                "summary": "Mixed severity issues.",
                "findings": [
                    audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                    audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling."),
                    audit_finding_json("Fix critical regression", "critical", "Git", "Fix the critical regression."),
                    audit_finding_json("Unknown severity", "low", "Git", "Do not include unknown.")
                ]
            }),
            AuditFindingsAction::QueueNow,
            Some(AuditSeverity::High),
        );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(app.active_tasks.len(), 2, "error: {:?}", app.error_message);
    assert_eq!(
        app.active_tasks
            .values()
            .map(|active| active.prompt.clone().unwrap())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "Fix the critical regression.".to_owned(),
            "Fix the queue apply race.".to_owned()
        ])
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 2 fix tasks")
    );
}

#[test]
fn audit_codebase_summary_min_severity_keeps_lower_findings_inspectable() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let (summary_task_id, summary_dir) =
        write_completed_audit_codebase_summary_task_with_action_and_min_severity(
            &root,
            json!({
                "summary": "Only lower severity issues.",
                "findings": [
                    audit_finding_json("Low issue", "low", "Queue", "Do not include low."),
                    audit_finding_json("Unknown severity", "low", "Git", "Do not include unknown.")
                ]
            }),
            AuditFindingsAction::QueueNow,
            Some(AuditSeverity::High),
        );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert_eq!(app.audit_findings_dialogs[0].findings.len(), 2);
    assert!(app.active_tasks.is_empty());
    assert!(app.backlog_items.is_empty());
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 0 fix tasks")
    );
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 130, 28);
    assert!(text.contains("Low issue"), "{text}");
}

#[test]
fn audit_codebase_summary_queue_now_action_creates_detached_fix_tasks() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "Two actionable issues.",
            "findings": [
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling.")
            ]
        }),
        AuditFindingsAction::QueueNow,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.active_tasks.len(), 2, "error: {:?}", app.error_message);
    assert!(
        app.active_tasks
            .values()
            .all(|active| active.tab_id.is_none())
    );
    assert!(app.active_tasks.values().all(|active| active.detached));
    let persisted_tasks = app
        .active_tasks
        .values()
        .map(|active| {
            let task_dir = active.task_dir.as_ref().expect("queued task dir").clone();
            assert!(task_metadata_path(&task_dir).exists());
            let metadata = read_active_task_metadata(active);
            assert_eq!(metadata.workflow_id, "plan_implement_review");
            assert_eq!(metadata.depends_on, vec![summary_task_id]);
            assert!(matches!(
                metadata.status,
                TaskStatus::Queued | TaskStatus::WaitingForDependencies
            ));
            let input = metadata.input.as_ref().unwrap();
            let fix_metadata = &input.input.as_ref().unwrap()["audit_codebase_fix"];
            assert_eq!(
                fix_metadata["summary_task_id"],
                json!(summary_task_id.to_string())
            );
            assert_eq!(fix_metadata["automatic_queue_now"], json!(true));
            let manifest = super::super::scheduler::read_tui_launch_manifest(&task_dir).unwrap();
            assert_eq!(
                manifest.workflow_options().unwrap().depends_on(),
                &[summary_task_id]
            );
            match &manifest.operation {
                crate::launch_manifest::TuiLaunchOperation::Start {
                    workflow_id,
                    input: manifest_input,
                    jobs,
                    options,
                } => {
                    assert_eq!(workflow_id, "plan_implement_review");
                    assert_eq!(*jobs, 1);
                    assert_eq!(manifest_input.user_prompt, input.user_prompt);
                    assert_eq!(options.depends_on(), &[summary_task_id]);
                    assert_eq!(
                        manifest_input.input.as_ref().unwrap()["audit_codebase_fix"]
                            ["automatic_queue_now"],
                        json!(true)
                    );
                }
                other => panic!("expected start workflow manifest, got {other:?}"),
            }
            (metadata.id, input.user_prompt.clone(), task_dir)
        })
        .collect::<Vec<_>>();
    let prompts = persisted_tasks
        .iter()
        .map(|(_, prompt, _)| prompt.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        prompts,
        BTreeSet::from([
            "Fix the queue apply race.".to_owned(),
            "Improve retry status handling.".to_owned()
        ])
    );
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|finding| matches!(finding.created, Some(AuditFindingCreatedTask::Queued(_))))
    );
    assert!(app.pending_audit_findings_dialog().is_some());
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 2 fix tasks")
    );

    let expected_tasks = persisted_tasks
        .iter()
        .map(|(task_id, prompt, _)| (*task_id, prompt.clone()))
        .collect::<BTreeMap<_, _>>();
    drop(app);

    let (mut restarted, restarted_tx, _) = test_app_with_channels(root.clone());
    restarted.max_active_tasks = 0;
    restarted.restore_queued_tasks(&restarted_tx);

    let restored_task_ids = restarted
        .active_tasks
        .values()
        .map(|active| active.task_id.expect("restored task id"))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        restored_task_ids,
        expected_tasks.keys().copied().collect::<BTreeSet<_>>()
    );
    for active in restarted.active_tasks.values() {
        assert!(active.tab_id.is_none());
        assert!(active.detached);
        assert_eq!(active.workflow_id, "plan_implement_review");
        let task_id = active.task_id.expect("restored task id");
        let expected_prompt = expected_tasks.get(&task_id).unwrap();
        assert_eq!(active.prompt.as_deref(), Some(expected_prompt.as_str()));
        let metadata = read_active_task_metadata(active);
        assert_eq!(metadata.workflow_id, "plan_implement_review");
        assert_eq!(metadata.depends_on, vec![summary_task_id]);
        let input = metadata.input.as_ref().unwrap();
        assert_eq!(input.user_prompt, *expected_prompt);
        let fix_metadata = &input.input.as_ref().unwrap()["audit_codebase_fix"];
        assert_eq!(fix_metadata["automatic_queue_now"], json!(true));
        assert_eq!(
            fix_metadata["summary_task_id"],
            json!(summary_task_id.to_string())
        );
    }
}

#[test]
fn audit_codebase_summary_empty_findings_automatic_action_creates_no_work() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "No actionable issues.",
            "findings": []
        }),
        AuditFindingsAction::QueueNow,
    );
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert!(app.audit_findings_dialogs[0].findings.is_empty());
    assert!(app.active_tasks.is_empty());
    assert!(app.backlog_items.is_empty());
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 0 fix tasks")
    );
}

#[test]
fn audit_codebase_summary_action_best_effort_reports_failures() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, _log_tx) = test_app_with_channels(root.clone());
    let (summary_task_id, summary_dir) = write_completed_audit_codebase_summary_task_with_action(
        &root,
        json!({
            "summary": "Two actionable issues.",
            "findings": [
                audit_finding_json("Fix queue apply race", "high", "Queue", "Fix the queue apply race."),
                audit_finding_json("Improve retry status", "medium", "TUI", "Improve retry status handling.")
            ]
        }),
        AuditFindingsAction::QueueNow,
    );
    let metadata_path = task_metadata_path(&summary_dir);
    let mut metadata: TaskMetadata = read_json(&metadata_path).unwrap();
    metadata.input.as_mut().unwrap().input.as_mut().unwrap()["audit_codebase"]["selected_workflow_id"] =
        json!("missing_workflow");
    write_json(&metadata_path, &metadata).unwrap();
    let task_key =
        seed_active_task_for_finished_task(&mut app, summary_task_id, summary_dir.clone());

    app.handle_tui_message_with_sender(
        TuiMessage::Task(TuiTaskMessage::Finished {
            task_key,
            result: Ok(crate::task_runner::TaskOutcome {
                task_id: summary_task_id,
                status: TaskStatus::Completed,
                task_dir: summary_dir,
            }),
        }),
        &app_tx,
    );

    assert!(app.active_tasks.is_empty());
    assert_eq!(app.audit_findings_dialogs.len(), 1);
    assert!(
        app.audit_findings_dialogs[0]
            .findings
            .iter()
            .all(|finding| finding.created.is_none())
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("audit findings ready; queued 0 fix tasks, 2 failed")
    );
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|message| message.contains("unknown workflow 'missing_workflow'"))
    );
}

#[test]
fn feature_suggestions_modal_renders_score_colored_wrapped_blocks_and_hits() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut added = feature_suggestion_item(
        "Saved filters",
        "Keeps repeated review filters ready.",
        40,
        "Common in Git clients.",
    );
    added.added = true;
    app.feature_suggestions_dialogs
        .push_back(FeatureSuggestionsDialog {
            task_id: uuid::Uuid::new_v4(),
            features: vec![
                feature_suggestion_item(
                    "Priority review sync",
                    "Reason wraps across multiple visual rows so reviewers can scan context without losing the add target during busy planning sessions.",
                    90,
                    "Common in AI coding tools.",
                ),
                feature_suggestion_item(
                    "Backlog triage",
                    "Makes repeated queue grooming easier.",
                    60,
                    "Common in backlog tools.",
                ),
                added,
            ],
            filter: FeatureSuggestionFilter::All,
            selected: 0,
            scroll: 0,
        });
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 82, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("[#01] [090] [local] Priority review sync"));
    assert!(text.contains("[#02] [060] [local] Backlog triage"));
    assert!(text.contains("[#03] [040] [local] Saved filters"));
    assert!(text.contains("[ Added ]"));
    assert!(!text.contains("web research succeeded"));

    let high = text_position(&buffer, "[#01] [090] [local] Priority review sync").unwrap();
    assert_eq!(buffer[high].fg, app.palette.selection_fg);
    assert_eq!(buffer[high].bg, app.palette.selection_bg);
    let selected_add = feature_suggestion_add_hit(&app, 0);
    let selected_add_cell = &buffer[(selected_add.area.x, selected_add.area.y)];
    assert_eq!(selected_add_cell.fg, app.palette.selection_fg);
    assert_eq!(selected_add_cell.bg, app.palette.selection_bg);
    assert!(selected_add_cell.modifier.contains(Modifier::BOLD));
    let reason = text_position(&buffer, "Reason wraps across multiple visual rows").unwrap();
    assert_eq!(
        reason.0,
        high.0
            + UnicodeWidthStr::width("[090] ") as u16
            + UnicodeWidthStr::width("Rationale: ") as u16
    );
    assert_eq!(buffer[reason].fg, app.palette.selection_fg);
    assert_eq!(buffer[reason].bg, app.palette.selection_bg);
    let wrapped_reason = text_position(&buffer, "without losing the add target").unwrap();
    assert_ne!(buffer[(reason.0, wrapped_reason.1)].symbol(), " ");
    assert_eq!(
        buffer[(reason.0, wrapped_reason.1)].fg,
        app.palette.selection_fg
    );
    assert_eq!(
        buffer[(reason.0, wrapped_reason.1)].bg,
        app.palette.selection_bg
    );

    let middle = text_position(&buffer, "[#02] [060] [local] Backlog triage").unwrap();
    assert_eq!(buffer[middle].fg, app.palette.accent);
    assert_ne!(buffer[middle].bg, app.palette.selection_bg);
    let middle_add = feature_suggestion_add_hit(&app, 1);
    let middle_add_cell = &buffer[(middle_add.area.x, middle_add.area.y)];
    assert_eq!(middle_add_cell.fg, app.palette.success);
    assert_ne!(middle_add_cell.fg, app.palette.accent);
    assert_ne!(middle_add_cell.bg, app.palette.selection_bg);
    assert!(middle_add_cell.modifier.contains(Modifier::BOLD));
    let low = text_position(&buffer, "[#03] [040] [local] Saved filters").unwrap();
    assert_eq!(buffer[low].fg, app.palette.warning);

    let first_hit = app
        .layout
        .feature_suggestion_row_hits
        .iter()
        .find(|hit| hit.index == 0)
        .copied()
        .expect("first feature hit");
    assert!(first_hit.area.height >= 3);
    let added_hit = feature_suggestion_add_hit(&app, 2);
    assert_eq!(added_hit.area.width, "[ Added ]".len() as u16);
    assert_eq!(added_hit.area.y, low.1);
    let added_cell = &buffer[(added_hit.area.x, added_hit.area.y)];
    assert_eq!(added_cell.fg, app.palette.muted);
    assert_ne!(added_cell.bg, app.palette.selection_bg);

    app.feature_suggestions_dialogs.front_mut().unwrap().scroll = 1;
    let _ = render_to_buffer(&mut app, 82, first_hit.area.height + 5);
    assert_eq!(
        app.layout
            .feature_suggestions_body_hit
            .as_ref()
            .unwrap()
            .scroll,
        1
    );

    let middle_hit = app
        .layout
        .feature_suggestion_row_hits
        .iter()
        .find(|hit| hit.index == 1)
        .copied()
        .expect("middle feature hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        middle_hit.area.x.saturating_add(6),
        middle_hit.area.y,
    ));
    assert_eq!(app.feature_suggestions_dialogs.front().unwrap().selected, 1);
}

#[test]
fn suggest_features_slash_rejects_interactive_mode_and_keeps_prompt() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/suggest-features git workflow".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/suggest-features is only available in workflow mode")
    );
    assert_eq!(app.composer.prompt, "/suggest-features git workflow");
    assert!(app.active_tasks.is_empty());
}

#[test]
fn suggest_features_slash_enqueues_hidden_run_with_focus_prompt() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt = "/suggest-features git client polish".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    assert_eq!(app.pending_feature_suggestions.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(
        active.workflow_id,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID
    );
    assert!(active.tab_id.is_none());
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.workflow_id,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID
    );
    assert!(metadata.favorite);
    assert_same_path(&metadata.target, &root);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "git client polish");
    assert!(input.image_attachments.is_empty());
    let suggest = &input.input.as_ref().unwrap()["suggest_features"];
    assert_eq!(suggest["selected_workflow_id"], json!("ask"));
    assert_eq!(suggest["focus_prompt"], json!("git client polish"));
    let recent = RecentTask {
        metadata: metadata.clone(),
        task_dir: active.task_dir.as_ref().unwrap().clone(),
    };
    assert_eq!(task_display_name(&recent), "git client polish");
    assert_eq!(active_task_display_name(active, None), "git client polish");
    assert_eq!(
        active_task_display_name(active, Some(&recent)),
        "git client polish"
    );
}

#[test]
fn suggest_features_slash_enqueues_hidden_run_with_blank_focus() {
    assert_blank_suggest_features_launch("/suggest-features");
    assert_blank_suggest_features_launch("/suggest-features    \t  ");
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
fn audit_codebase_slash_rejects_interactive_mode() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.composer.mode = ComposerMode::Interactive;
    app.composer.prompt = "/audit-codebase queue apply".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(
        app.error_message.as_deref(),
        Some("/audit-codebase is only available in workflow mode")
    );
    assert_eq!(app.composer.prompt, "/audit-codebase queue apply");
    assert!(app.active_tasks.is_empty());
}

#[test]
fn audit_codebase_slash_enqueues_hidden_extractor_with_ask_options() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.workflow_overrides
        .entry("ask".to_owned())
        .or_default()
        .insert(
            "ask".to_owned(),
            WorkflowNodeOverride {
                model: Some("gpt-audit".to_owned()),
                ..WorkflowNodeOverride::default()
            },
        );
    app.composer.prompt = format!(
        "/audit-codebase --depends-on {dependency} --deep --max-modules 3 --findings-action queue-now --min-severity warning --yes queue apply"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    assert_eq!(app.pending_audit_codebase_extractors.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    assert_eq!(
        active.workflow_id,
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID
    );
    assert!(active.tab_id.is_none());
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.workflow_id,
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID
    );
    assert_eq!(metadata.title, AUDIT_CODEBASE_MODULES_TITLE);
    assert_eq!(metadata.depends_on, vec![dependency]);
    assert_same_path(&metadata.target, &root);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "queue apply");
    assert!(input.image_attachments.is_empty());
    let audit = &input.input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(audit["focus"], json!("queue apply"));
    assert_eq!(audit["deep"], json!(true));
    assert_eq!(audit["max_modules"], json!(3));
    assert_eq!(audit["findings_action"], json!("queue-now"));
    assert_eq!(audit["min_severity"], json!("medium"));
    assert_eq!(
        audit["selected_workflow_id"],
        json!("plan_implement_review")
    );
    let request = app
        .pending_audit_codebase_extractors
        .values()
        .next()
        .unwrap();
    assert_eq!(request.options.depends_on(), &[dependency]);
    assert!(request.deep);
    assert_eq!(request.max_modules, 3);
    assert!(request.yes);
    assert_eq!(request.findings_action, AuditFindingsAction::QueueNow);
    assert_eq!(request.min_severity, Some(AuditSeverity::Medium));
    assert_eq!(request.selected_workflow_id, "plan_implement_review");
    assert_eq!(
        request.selected_workflow_options.depends_on(),
        &[dependency]
    );
    assert_eq!(
        request
            .options
            .harness_override_for_step("ask")
            .and_then(|override_config| override_config.model.as_deref()),
        Some("gpt-audit")
    );
    let manifest = super::super::scheduler::read_tui_launch_manifest(
        active.task_dir.as_ref().expect("run dir"),
    )
    .unwrap();
    let restored_request = manifest
        .audit_codebase_request()
        .expect("audit request in manifest");
    assert_eq!(restored_request.focus, "queue apply");
    assert_eq!(restored_request.options.depends_on(), &[dependency]);
    assert_eq!(
        restored_request.findings_action,
        AuditFindingsAction::QueueNow
    );
    assert_eq!(restored_request.min_severity, Some(AuditSeverity::Medium));
    assert_eq!(
        restored_request.selected_workflow_id,
        "plan_implement_review"
    );
    assert_eq!(
        restored_request.selected_workflow_options.depends_on(),
        &[dependency]
    );
    assert!(
        manifest
            .workflow_options()
            .unwrap()
            .harness_override_for_step("ask")
            .is_none()
    );
}

#[test]
fn audit_codebase_slash_empty_focus_names_hidden_extractor_module_detection() {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.composer.prompt = "/audit-codebase".to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    assert_eq!(app.pending_audit_codebase_extractors.len(), 1);
    let active = app.active_tasks.values().next().unwrap();
    let metadata = read_active_task_metadata(active);
    assert_eq!(metadata.title, AUDIT_CODEBASE_MODULES_TITLE);
    assert_eq!(
        metadata.workflow_id,
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID
    );
    assert_same_path(&metadata.target, &root);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "");
    let audit = &input.input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(audit["focus"], json!(""));
    assert_eq!(audit["findings_action"], json!("dialog"));
    assert_eq!(
        audit["selected_workflow_id"],
        json!("plan_implement_review")
    );
}

#[test]
fn completed_audit_codebase_extractor_creates_normal_tasks_and_summary() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.workflow_overrides
        .entry("ask".to_owned())
        .or_default()
        .insert(
            "ask".to_owned(),
            WorkflowNodeOverride {
                model: Some("gpt-audit-visible".to_owned()),
                ..WorkflowNodeOverride::default()
            },
        );
    let options = app.workflow_options("ask").with_depends_on([dependency]);
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "queue apply",
        json!({
            "modules": [
                audit_module_json("Queue", ["src/queue.rs"]),
                audit_module_json("TUI", ["src/tui"])
            ]
        }),
    );
    let selected_workflow_options = TaskOptions::default().with_depends_on([dependency]);
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root.clone(),
            options,
            focus: "queue apply".to_owned(),
            deep: false,
            max_modules: 4,
            yes: false,
            findings_action: AuditFindingsAction::Backlog,
            min_severity: Some(AuditSeverity::High),
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options,
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.pending_audit_codebase_extractors.is_empty());
    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.active_tasks.len(), 12);
    assert!(
        app.active_tasks
            .values()
            .all(|active| active.tab_id.is_none())
    );

    let mut child_tasks = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .filter(|metadata| {
            metadata.workflow_id == "ask"
                && metadata
                    .input
                    .as_ref()
                    .and_then(|input| input.input.as_ref())
                    .and_then(|input| input["audit_codebase"]["kind"].as_str())
                    .is_some_and(|kind| matches!(kind, "inventory" | "audit"))
        })
        .collect::<Vec<_>>();
    child_tasks.sort_by_key(|metadata| {
        metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"]["kind"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    assert_eq!(child_tasks.len(), 11);
    for child in &child_tasks {
        assert_single_step_ask(child);
    }
    assert!(
        child_tasks
            .iter()
            .all(|metadata| metadata.parent_subtask.is_none())
    );
    assert!(
        child_tasks
            .iter()
            .all(|metadata| matches!(&metadata.kind, TaskKind::Workflow))
    );
    assert!(child_tasks.iter().all(|metadata| !metadata.serial));
    assert!(child_tasks.iter().all(|metadata| !metadata.favorite));
    assert!(
        child_tasks
            .iter()
            .all(|metadata| metadata.depends_on == vec![dependency])
    );
    assert!(
        child_tasks
            .iter()
            .all(|metadata| metadata.workflow_id == "ask")
    );
    assert!(child_tasks.iter().any(|metadata| {
        metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"]["kind"]
            == json!("inventory")
    }));
    assert!(child_tasks.iter().any(|metadata| {
        metadata
            .input
            .as_ref()
            .unwrap()
            .user_prompt
            .contains("security bugs/trust boundaries")
    }));
    assert!(child_tasks.iter().all(|metadata| {
        !metadata
            .input
            .as_ref()
            .unwrap()
            .user_prompt
            .contains("Minimum severity:")
    }));
    assert!(
        app.recent_tasks
            .iter()
            .all(|recent| !matches!(recent.metadata.kind, TaskKind::SubtaskGroup { .. }))
    );

    let summary = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .find(|metadata| {
            metadata.parent_subtask.is_none()
                && metadata
                    .input
                    .as_ref()
                    .and_then(|input| input.input.as_ref())
                    .is_some_and(|input| input["audit_codebase"]["kind"] == json!("summary"))
        })
        .expect("summary task");
    let child_ids = child_tasks
        .iter()
        .map(|metadata| metadata.id)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        summary.depends_on.iter().copied().collect::<BTreeSet<_>>(),
        child_ids
            .into_iter()
            .chain([dependency])
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(
        summary.workflow_id,
        crate::workflows::AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID
    );
    assert!(summary.favorite);
    assert!(summary.parent_subtask.is_none());
    let summary_prompt = &summary.input.as_ref().unwrap().user_prompt;
    assert!(summary_prompt.contains("Return structured JSON"));
    assert!(summary_prompt.contains("latest `output.md`"));
    assert!(summary_prompt.contains("Minimum severity: high"));
    assert!(summary_prompt.contains("Return all supported findings so the user can inspect them"));
    assert!(summary_prompt.contains(
        "high threshold is runtime-owned and applies only to batch Backlog/Queue eligibility"
    ));
    let summary_audit = &summary.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(
        summary_audit["selected_workflow_id"],
        json!("plan_implement_review")
    );
    assert_eq!(summary_audit["findings_action"], json!("backlog"));
    assert_eq!(summary_audit["min_severity"], json!("high"));
    assert_eq!(
        summary_audit["selected_task_options"]["depends_on"],
        json!([dependency.to_string()])
    );
    assert!(
        summary
            .graph
            .as_ref()
            .unwrap()
            .step(crate::workflows::AUDIT_CODEBASE_SUMMARY_STEP_ID)
            .unwrap()
            .harness_role
            == Some(HarnessRole::WorkflowPlan)
    );

    for active in app.active_tasks.values() {
        let manifest = super::super::scheduler::read_tui_launch_manifest(
            active.task_dir.as_ref().expect("run dir"),
        )
        .unwrap();
        assert!(
            manifest
                .workflow_options()
                .unwrap()
                .harness_override_for_step("ask")
                .and_then(|override_config| override_config.model.as_deref())
                == Some("gpt-audit-visible")
        );
    }
}

#[test]
fn completed_deep_audit_codebase_extractor_creates_refiners_and_pairs_audits() {
    let (_temp, root) = temp_git_root();
    let (dependency, _) = write_completed_ask_task(&root, "ask", "Dependency", "# Done");
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.workflow_overrides
        .entry("ask".to_owned())
        .or_default()
        .insert(
            "ask".to_owned(),
            WorkflowNodeOverride {
                model: Some("gpt-audit-visible".to_owned()),
                ..WorkflowNodeOverride::default()
            },
        );
    let options = app.workflow_options("ask").with_depends_on([dependency]);
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "queue apply",
        json!({
            "modules": [
                audit_module_json("Queue", ["src/queue.rs"])
            ]
        }),
    );
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root.clone(),
            options,
            focus: "queue apply".to_owned(),
            deep: true,
            max_modules: 4,
            yes: false,
            findings_action: AuditFindingsAction::Dialog,
            min_severity: None,
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options: TaskOptions::default().with_depends_on([dependency]),
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.pending_audit_codebase_extractors.is_empty());
    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.active_tasks.len(), 16);
    assert!(
        app.active_tasks
            .values()
            .all(|active| active.tab_id.is_none())
    );

    let runs = app
        .active_tasks
        .values()
        .map(|active| {
            (
                read_active_task_metadata(active),
                active.task_dir.as_ref().unwrap().clone(),
            )
        })
        .collect::<Vec<_>>();
    let audit_kind = |metadata: &TaskMetadata| {
        metadata
            .input
            .as_ref()
            .and_then(|input| input.input.as_ref())
            .and_then(|input| input.get("audit_codebase"))
            .and_then(|audit| audit.get("kind"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let inventory_tasks = runs
        .iter()
        .filter(|(metadata, _)| audit_kind(metadata).as_deref() == Some("inventory"))
        .collect::<Vec<_>>();
    let refiner_tasks = runs
        .iter()
        .filter(|(metadata, _)| audit_kind(metadata).as_deref() == Some("prompt_refinement"))
        .collect::<Vec<_>>();
    let audit_tasks = runs
        .iter()
        .filter(|(metadata, _)| audit_kind(metadata).as_deref() == Some("audit"))
        .collect::<Vec<_>>();

    assert_eq!(inventory_tasks.len(), 1);
    assert_eq!(refiner_tasks.len(), 7);
    assert_eq!(audit_tasks.len(), 7);
    for (child, _) in inventory_tasks.iter().chain(&audit_tasks) {
        assert_single_step_ask(child);
    }
    assert!(refiner_tasks.iter().all(|(metadata, _)| {
        metadata.workflow_id == crate::workflows::AUDIT_CODEBASE_PROMPT_WORKFLOW_ID
            && metadata.parent_subtask.is_none()
            && !metadata.serial
            && metadata.depends_on == vec![dependency]
    }));
    assert!(audit_tasks.iter().all(|(metadata, _)| {
        metadata.workflow_id == "ask" && metadata.parent_subtask.is_none() && !metadata.serial
    }));

    let refiner_ids = refiner_tasks
        .iter()
        .map(|(metadata, _)| metadata.id)
        .collect::<BTreeSet<_>>();
    let refiner_by_pair = refiner_tasks
        .iter()
        .map(|(metadata, task_dir)| {
            let audit = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
            let key = (
                audit["module"].as_str().unwrap().to_owned(),
                audit["category"].as_str().unwrap().to_owned(),
            );
            (key, (metadata.id, task_dir.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    for (metadata, task_dir) in &refiner_tasks {
        let manifest = super::super::scheduler::read_tui_launch_manifest(task_dir).unwrap();
        assert!(
            manifest
                .workflow_options()
                .unwrap()
                .harness_override_for_step("ask")
                .is_none()
        );
        assert!(
            metadata
                .graph
                .as_ref()
                .unwrap()
                .step(crate::workflows::AUDIT_CODEBASE_PROMPT_STEP_ID)
                .unwrap()
                .harness_role
                == Some(HarnessRole::WorkflowPlan)
        );
    }

    for (metadata, task_dir) in &audit_tasks {
        let audit = &metadata.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
        let key = (
            audit["module"].as_str().unwrap().to_owned(),
            audit["category"].as_str().unwrap().to_owned(),
        );
        let (refiner_id, refiner_dir) = refiner_by_pair.get(&key).expect("paired refiner");
        assert_eq!(
            audit["prompt_refinement_task_id"],
            json!(refiner_id.to_string())
        );
        let actual_refinement_artifact =
            PathBuf::from(audit["prompt_refinement_artifact"].as_str().unwrap());
        let expected_refinement_artifact = refiner_dir
            .join("01-audit-codebase-prompt")
            .join("output.json")
            .into_std_path_buf();
        assert_eq!(actual_refinement_artifact, expected_refinement_artifact);
        assert_eq!(
            metadata.depends_on.iter().copied().collect::<BTreeSet<_>>(),
            [dependency, *refiner_id]
                .into_iter()
                .collect::<BTreeSet<_>>()
        );
        let prompt = &metadata.input.as_ref().unwrap().user_prompt;
        assert!(prompt.contains("audit-codebase-prompt"));
        assert!(prompt.contains("output.json"));
        assert!(prompt.contains("improved_prompt"));
        assert!(prompt.contains("primary search prompt"));

        let manifest = super::super::scheduler::read_tui_launch_manifest(task_dir).unwrap();
        assert_eq!(
            manifest
                .workflow_options()
                .unwrap()
                .harness_override_for_step("ask")
                .and_then(|override_config| override_config.model.as_deref()),
            Some("gpt-audit-visible")
        );
    }

    let summary = runs
        .iter()
        .find(|(metadata, _)| audit_kind(metadata).as_deref() == Some("summary"))
        .expect("summary task");
    let inventory_ids = inventory_tasks
        .iter()
        .map(|(metadata, _)| metadata.id)
        .collect::<BTreeSet<_>>();
    let audit_ids = audit_tasks
        .iter()
        .map(|(metadata, _)| metadata.id)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        summary
            .0
            .depends_on
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        inventory_ids
            .iter()
            .copied()
            .chain(audit_ids.iter().copied())
            .chain([dependency])
            .collect::<BTreeSet<_>>()
    );
    assert!(
        summary
            .0
            .depends_on
            .iter()
            .all(|task_id| !refiner_ids.contains(task_id))
    );
    let summary_audit =
        &summary.0.input.as_ref().unwrap().input.as_ref().unwrap()["audit_codebase"];
    assert_eq!(
        uuid_set_from_json_array(&summary_audit["child_task_ids"]),
        inventory_ids
            .iter()
            .copied()
            .chain(audit_ids.iter().copied())
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(
        uuid_set_from_json_array(&summary_audit["audit_task_ids"]),
        audit_ids
    );
    assert_eq!(
        uuid_set_from_json_array(&summary_audit["prompt_refinement_task_ids"]),
        refiner_ids
    );
}

#[test]
fn audit_codebase_large_fanout_requires_confirmation_without_yes() {
    let (_temp, root) = temp_git_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "everything",
        json!({
            "modules": (0..8)
                .map(|index| audit_module_json(format!("Module {index}"), [format!("src/module_{index}")]))
                .collect::<Vec<_>>()
        }),
    );
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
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
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.active_tasks.is_empty());
    assert!(matches!(
        app.confirmation.as_ref(),
        Some((_, ConfirmAction::RunAuditCodebaseFanout { .. }))
    ));
    assert!(app.confirmation.as_ref().unwrap().0.contains("114 task(s)"));
    assert!(
        app.confirmation
            .as_ref()
            .unwrap()
            .0
            .contains("56 prompt-refinement task(s)")
    );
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

#[test]
fn completed_audit_codebase_extractor_dedupes_and_truncates_modules_for_display_fanout() {
    let (_temp, root) = temp_git_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let (task_id, task_dir) = write_completed_audit_codebase_modules_task(
        &root,
        "everything",
        json!({
            "modules": [
                audit_module_json("Queue", ["src/queue.rs"]),
                audit_module_json("queue", ["src/queue.rs"]),
                audit_module_json("TUI", ["src/tui"]),
                audit_module_json("Git", ["src/git.rs"])
            ]
        }),
    );
    app.pending_audit_codebase_extractors.insert(
        task_id,
        AuditCodebaseExtractorRequest {
            target: root,
            options: TaskOptions::default(),
            focus: "everything".to_owned(),
            deep: false,
            max_modules: 2,
            yes: false,
            findings_action: AuditFindingsAction::Dialog,
            min_severity: None,
            selected_workflow_id: "plan_implement_review".to_owned(),
            selected_workflow_options: TaskOptions::default(),
        },
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    let audit_modules = app
        .active_tasks
        .values()
        .map(read_active_task_metadata)
        .filter_map(|metadata| {
            let audit = metadata
                .input
                .as_ref()?
                .input
                .as_ref()?
                .get("audit_codebase")?;
            (audit.get("kind")?.as_str()? == "audit")
                .then(|| audit.get("module")?.as_str().map(str::to_owned))
                .flatten()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        audit_modules,
        ["Queue".to_owned(), "TUI".to_owned()]
            .into_iter()
            .collect::<BTreeSet<_>>()
    );
    assert_eq!(app.active_tasks.len(), 12);
}

#[test]
fn completed_suggest_features_valid_output_sorts_and_skips_generic_dialog() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    let features = [
        ("Top", "Highest score.", 95, "Strong signal."),
        ("Ninety", "Nine out of ten.", 90, "Common signal."),
        ("Eighty", "High value.", 80, "Common signal."),
        ("Seventy", "Useful polish.", 70, "Common signal."),
        ("Sixty", "Helpful flow.", 60, "Common signal."),
        ("Fifty", "Solid improvement.", 50, "Common signal."),
        ("Forty", "Lower priority.", 40, "Common signal."),
        ("Thirty", "Nice to have.", 30, "Common signal."),
        ("Twenty", "Small improvement.", 20, "Common signal."),
        ("Ten", "Tiny improvement.", 10, "Common signal."),
    ]
    .into_iter()
    .map(|(title, rationale, score, evidence)| {
        json!({
            "title": title,
            "rationale": rationale,
            "score": score,
            "evidence": [{
                "kind": "local_inference",
                "summary": evidence,
                "url": null
            }]
        })
    })
    .collect::<Vec<_>>();
    let (task_id, task_dir) = write_completed_feature_suggestions_task(
        &root,
        json!({
            "research_status": "unavailable",
            "research_summary": "Local inference only.",
            "features": features
        }),
    );
    app.pending_feature_suggestions.insert(task_id);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.pending_feature_suggestions.is_empty());
    assert!(app.completion_result_dialogs.is_empty());
    assert_eq!(app.feature_suggestions_dialogs.len(), 1);
    let dialog = app.feature_suggestions_dialogs.front().unwrap();
    assert_eq!(dialog.features.len(), 10);
    assert!(
        dialog
            .features
            .iter()
            .all(|item| (1..=100).contains(&item.suggestion.score))
    );
    assert_eq!(
        dialog
            .features
            .iter()
            .map(|item| item.suggestion.title.as_str())
            .collect::<Vec<_>>(),
        vec![
            "Top", "Ninety", "Eighty", "Seventy", "Sixty", "Fifty", "Forty", "Thirty", "Twenty",
            "Ten"
        ]
    );
    assert_eq!(dialog.features[0].suggestion.score, 95);
    assert_eq!(dialog.features[0].suggestion.rationale, "Highest score.");
    assert_eq!(
        dialog.features[0].suggestion.evidence[0].summary,
        "Strong signal."
    );
}

#[test]
fn markdown_backlog_detail_generated_link() {
    let (_tmp, root) = temp_root();
    let folder = root.join(".forgra/notes");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("output.md"), "# Result").unwrap();
    add_backlog_item(
        &root,
        "Check notes\n\n[Read output](.forgra/notes/output.md)".into(),
        "ask".into(),
        Vec::new(),
        &[],
    )
    .unwrap();
    let mut app = test_app(root);
    app.set_side_panel_visible(false);
    app.open_selected_backlog_detail();
    let origin = app.active_tab_id();
    let (x, y) = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 95, 40);
        let buffer = render_to_buffer(&mut app, 72, 40);
        text_position(&buffer, "output.md").unwrap()
    };
    assert!(app.activate_document_link(x, y));
    assert!(
        matches!(active_tab_kind(&app),Some(MainTabKind::File(f)) if f.path==folder.join("output.md"))
    );
    app.close_active_tab();
    assert_eq!(app.active_tab_id(), origin);
}
