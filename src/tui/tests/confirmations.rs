use super::*;

#[test]
fn apply_confirmation_enqueues_fresh_item_after_reworked_apply() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let run = persist_dashboard_recent_task(
        &root,
        dashboard_recent_task(&root, "reworked apply", TaskStatus::Completed),
    );
    write_dashboard_final_patch(&run);
    let task_id = run.metadata.id;
    enqueue_task_commit(&root, task_id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    let store = QueueStore::new(root.clone());
    let items = store.list_items().unwrap();
    let previous_sync_id = items
        .iter()
        .find(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
        .expect("seeded remote sync item")
        .id;
    let reworked_id = items
        .iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
        })
        .expect("seeded task apply item")
        .id;
    let mut previous_sync = store.read_item(previous_sync_id).unwrap();
    previous_sync.status = QueueItemStatus::Succeeded;
    previous_sync.phase = QueuePhase::Completed;
    store.write_item(&previous_sync).unwrap();
    let mut reworked = store.read_item(reworked_id).unwrap();
    reworked.status = QueueItemStatus::Reworked;
    reworked.phase = QueuePhase::Completed;
    store.write_item(&reworked).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let should_quit = app
        .execute_confirmed(ConfirmAction::ApplyFinal { task_id }, &app_tx, &log_tx)
        .unwrap();

    assert!(!should_quit);
    let items = &app.queue_items;
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(item.kind, QueueItemKind::RemoteSync { .. }))
            .count(),
        2
    );
    assert!(
        items
            .iter()
            .any(|item| item.id == previous_sync_id && item.status == QueueItemStatus::Succeeded)
    );
    let apply_items = items
        .iter()
        .filter(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id)
        })
        .collect::<Vec<_>>();
    assert_eq!(apply_items.len(), 2);
    assert!(
        apply_items
            .iter()
            .any(|item| { item.id == reworked_id && item.status == QueueItemStatus::Reworked })
    );
    let fresh = apply_items
        .iter()
        .find(|item| item.id != reworked_id)
        .expect("fresh task apply item");
    assert_eq!(fresh.status, QueueItemStatus::Pending);
    assert_eq!(fresh.phase, QueuePhase::Queued);
    assert_eq!(
        app.status_message,
        Some(format!("queued apply item {}", fresh.id))
    );
}

#[test]
fn adaptive_confirmation_scrolls_and_refits_without_io() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.confirmation = Some((
        numbered_plan_lines(100),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    let _guard = super::super::guarded_fs::forbid_io();
    for (w, h) in [(90, 20), (200, 60), (70, 16)] {
        let text = render_to_text(&mut app, w, h);
        assert!(text.contains("scroll"));
        let y = app.layout.confirmation_button_hits[0].area.y;
        let x = app.layout.confirmation_button_hits[0].area.x;
        let old = app.confirmation_scroll;
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::ScrollDown, x, y - 1),
            &tx,
            &logs,
        )
        .unwrap();
        assert!(app.confirmation_scroll > old);
        for key in [KeyCode::End, KeyCode::Up, KeyCode::Home, KeyCode::Down] {
            app.handle_key(KeyEvent::new(key, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
            render_to_text(&mut app, w, h);
            assert_eq!(app.layout.confirmation_button_hits[0].area.y, y);
            assert_eq!(app.confirmation_scroll == 0, key == KeyCode::Home);
        }
    }
    let saved = app.confirmation_scroll;
    render_to_text(&mut app, 200, 130);
    assert_eq!(app.confirmation_scroll, 0);
    render_to_text(&mut app, 70, 16);
    assert_eq!(app.confirmation_scroll, saved);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &logs)
        .unwrap();
    assert!(app.confirmation.is_none());
    assert_eq!(app.confirmation_scroll, 0);
}

#[test]
fn confirmation_dialog_renders_clickable_buttons() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.confirmation = Some((
        "Apply final patch?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let text = render_to_text(&mut app, 90, 20);
    let popup = confirmation_popup_rect(Rect::new(0, 0, 90, 20), "Apply final patch?");
    let long_popup = confirmation_popup_rect(
        Rect::new(0, 0, 90, 20),
        "Queue final patch application from run 12345678-1234-1234-1234-123456789abc?",
    );

    assert!(popup.width < 72);
    assert!(popup.height < 9);
    assert!(long_popup.width <= 72);
    assert!(long_popup.height > popup.height);
    assert!(text.contains("Confirm"));
    assert!(text.contains("Cancel"));
    assert!(!text.contains("Enter"));
    assert!(!text.contains("Esc"));
    assert!(
        app.layout
            .confirmation_button_hits
            .iter()
            .any(|hit| { hit.button == ConfirmationButton::Confirm && hit.area.width > 0 })
    );
    assert!(
        app.layout
            .confirmation_button_hits
            .iter()
            .any(|hit| { hit.button == ConfirmationButton::Cancel && hit.area.width > 0 })
    );
    for hit in &app.layout.confirmation_button_hits {
        assert!(point_in_rect(hit.area.x, hit.area.y, popup));
    }
}

#[test]
fn failure_checkpoint_dialog_continue_retry_with_feedback_and_block_dispatch() {
    let (_continue_temp, continue_root) = temp_root();
    let continue_run = waiting_question_task_with_id(
        &continue_root,
        None,
        "checkpoint",
        "approval",
        "Step failed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "approval".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let continue_store =
        ArtifactStore::find_from(&continue_root, continue_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            continue_hit.area.x,
            continue_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = continue_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert_eq!(
        metadata.step("approval").unwrap().status,
        StepStatus::Skipped
    );

    let (_retry_temp, retry_root) = temp_root();
    let retry_run = waiting_question_task_with_id(
        &retry_root,
        None,
        "checkpoint",
        "approval",
        "Step failed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "approval".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let retry_store = ArtifactStore::find_from(&retry_root, retry_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(retry_root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(retry_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let retry = approval_button_hit(&app, ApprovalButton::Retry);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.area.x,
            retry.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "try again".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let retries = retry_store.failure_retries_for_step("approval").unwrap();
    assert_eq!(retries.len(), 1);
    assert!(!retries[0].automatic);
    assert_eq!(retries[0].feedback, "try again");
    let metadata = retry_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert_eq!(
        metadata.step("approval").unwrap().status,
        StepStatus::Pending
    );

    let (_block_temp, block_root) = temp_root();
    let block_run = waiting_question_task_with_id(
        &block_root,
        None,
        "checkpoint",
        "approval",
        "Step failed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "approval".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let block_store = ArtifactStore::find_from(&block_root, block_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(block_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let block = approval_button_hit(&app, ApprovalButton::Block);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            block.area.x,
            block.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let metadata = block_store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Blocked);
    assert_eq!(
        metadata.step("approval").unwrap().status,
        StepStatus::Blocked
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("task {} blocked", block_run.metadata.id).as_str())
    );
}

#[test]
fn implementation_checkpoint_dialog_renders_structured_result() {
    let (_temp, root) = temp_root();
    let prompt = "Step completed. Continue, retry, or stop the workflow.";
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "implement",
        prompt,
        UserQuestionPresentation::Checkpoint {
            step: "implement".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        step_artifact_path(&run, "implement"),
        &json!({
            "summary": "Implemented the requested changes.",
            "changed_files": [
                "src/lib.rs",
                "tests/added_only.rs",
                "docs/modified_only.md",
                "README.md",
                "assets/logo.bin"
            ],
            "file_line_stats": [
                {
                    "path": "src/lib.rs",
                    "deleted": 1,
                    "added": 12,
                    "modified": 3
                },
                {
                    "path": "tests/added_only.rs",
                    "deleted": 0,
                    "added": 2,
                    "modified": 0
                },
                {
                    "path": "docs/modified_only.md",
                    "deleted": 0,
                    "added": 0,
                    "modified": 7
                },
                {
                    "path": "README.md",
                    "deleted": 0,
                    "added": 0,
                    "modified": 0
                },
                {
                    "path": "assets/logo.bin",
                    "deleted": 0,
                    "added": 0,
                    "modified": 0
                }
            ],
            "validation_summary": "cargo fmt --check passed. cargo clippy passed; cargo test passed!",
            "patch_artifact": "01-implement/patch.patch"
        }),
    )
    .unwrap();
    let question_path = pending_question_path(&run, "implement");
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    question["output_schema"] = json!({
        "title": "ImplementationResult",
        "type": "object"
    });
    write_json(&question_path, &question).unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Implementation Result"));
    assert!(text.contains("Validation summary"));
    let body_text = buffer_area_text(
        &buffer,
        app.layout
            .approval_body_hit
            .as_ref()
            .expect("approval body")
            .text_area,
    );
    assert!(
        body_text.contains("cargo fmt --check passed.")
            && body_text.contains("cargo clippy passed")
            && body_text.contains("cargo test passed!"),
        "{body_text}"
    );
    assert!(text.contains("Changed files (5)"));
    assert!(text.contains("src/lib.rs"));
    assert!(text.contains("-1  +12  ~3"));
    assert!(text.contains("tests/added_only.rs"));
    assert!(text.contains("docs/modified_only.md"));
    assert!(text.contains("README.md"));
    assert!(!text.contains("-0"));
    assert!(!text.contains("+0"));
    assert!(!text.contains("~0"));
    assert!(text.contains("assets/logo.bin"));
    assert!(!text.contains("line stats unavailable"));
    assert!(!text.contains("Patch artifact"));
    assert!(!text.contains("patches/implement.patch"));
    assert!(text.contains("[ Continue ]"));
    assert!(text.contains("[ View Diffs ]"));
    assert!(text.contains("[ Retry ]"));
    assert!(text.contains("[ Stop ]"));
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::ViewDiffs && hit.area.width > 0)
    );
    assert!(!text.contains("\"changed_files\""));
    assert!(!text.contains("\"validation_summary\""));
    assert!(!text.contains(prompt));
    let stats_row = row_containing(&buffer, "src/lib.rs").expect("src/lib.rs row");
    let deleted_badge =
        text_position_in_row(&buffer, "-1", stats_row).expect("deleted count badge");
    let added_badge = text_position_in_row(&buffer, "+12", stats_row).expect("added count badge");
    let modified_badge =
        text_position_in_row(&buffer, "~3", stats_row).expect("modified count badge");
    assert_eq!(buffer[deleted_badge].fg, app.palette.error);
    assert_eq!(buffer[added_badge].fg, app.palette.success);
    assert_eq!(buffer[modified_badge].fg, app.palette.warning);
    assert_eq!(buffer[deleted_badge].bg, Color::Reset);
    assert_eq!(buffer[added_badge].bg, Color::Reset);
    assert_eq!(buffer[modified_badge].bg, Color::Reset);
    assert_ne!(buffer[deleted_badge].bg, app.palette.diff_delete_bg);
    assert_ne!(buffer[added_badge].bg, app.palette.diff_add_bg);
    assert_ne!(buffer[modified_badge].bg, app.palette.diff_modify_bg);
    let added_only_row =
        row_containing(&buffer, "tests/added_only.rs").expect("tests/added_only.rs row");
    let added_only_badge =
        text_position_in_row(&buffer, "+2", added_only_row).expect("added-only count badge");
    assert_eq!(added_only_badge.0, added_badge.0);
    assert_eq!(buffer[added_only_badge].fg, app.palette.success);
    assert_eq!(buffer[added_only_badge].bg, Color::Reset);
    assert_ne!(buffer[added_only_badge].bg, app.palette.diff_add_bg);
    let modified_only_row =
        row_containing(&buffer, "docs/modified_only.md").expect("docs/modified_only.md row");
    let modified_only_badge =
        text_position_in_row(&buffer, "~7", modified_only_row).expect("modified-only count badge");
    assert_eq!(modified_only_badge.0, modified_badge.0);
    assert_eq!(buffer[modified_only_badge].fg, app.palette.warning);
    assert_eq!(buffer[modified_only_badge].bg, Color::Reset);
    assert_ne!(buffer[modified_only_badge].bg, app.palette.diff_modify_bg);
    let asset_row = row_containing(&buffer, "assets/logo.bin").expect("assets/logo.bin row");
    let asset_text = buffer_row_text(&buffer, asset_row, 0, buffer.area.width);
    assert!(!asset_text.contains("line stats unavailable"));
    let zero_stats_row = row_containing(&buffer, "README.md").expect("README.md row");
    let zero_stats_text = buffer_row_text(&buffer, zero_stats_row, 0, buffer.area.width);
    assert!(zero_stats_text.contains("README.md"));
    assert!(!zero_stats_text.contains("line stats unavailable"));
    assert_approval_body_starts_inside_margin(&buffer, &app);
}

#[test]
fn implementation_checkpoint_view_diffs_button_requires_changed_files() {
    let (_temp, root) = temp_root();
    let run = implementation_checkpoint_task(&root, &[]);

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(!text.contains("[ View Diffs ]"));
    assert!(
        !app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::ViewDiffs)
    );
}

#[test]
fn implementation_checkpoint_view_diffs_mouse_activation_opens_tabs() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    fs::write(worktree.join("tracked.txt"), "changed by mouse\n").unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    let hit = approval_button_hit(&app, ApprovalButton::ViewDiffs);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::GitDiff(GitDiffTab {
            target: GitDiffTarget::AgentWorktree(target),
            ..
        })) if target.path == "tracked.txt"
    ));
}

#[test]
fn implementation_checkpoint_view_diffs_focus_and_large_confirmation() {
    let (_temp, root) = temp_git_root();
    let changed = [
        "file_1.txt",
        "file_2.txt",
        "file_3.txt",
        "file_4.txt",
        "file_5.txt",
        "file_6.txt",
    ];
    let mut run = implementation_checkpoint_task(&root, &changed);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    for path in changed {
        fs::write(worktree.join(path), format!("{path}\n")).unwrap();
    }

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_buffer(&mut app, 110, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_buffer(&mut app, 110, 30);
    let buttons = app
        .layout
        .approval_button_hits
        .iter()
        .map(|hit| hit.button)
        .collect::<Vec<_>>();
    assert_eq!(
        buttons,
        vec![
            ApprovalButton::Continue,
            ApprovalButton::ViewDiffs,
            ApprovalButton::Retry,
            ApprovalButton::Block
        ]
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(matches!(
        app.confirmation.as_ref().map(|(_, action)| action),
        Some(ConfirmAction::ViewImplementationDiffs { task_id, step_id, .. })
            if *task_id == run.metadata.id && step_id == "implement"
    ));
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::GitDiff(_)))
    );
}

#[test]
fn visible_checkpoint_stays_open_while_live_question_waits_until_dismissed() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    let checkpoint = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "plan",
        "Approve the generated plan?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(checkpoint.metadata.id));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan"));
    assert!(!text.contains("Plan Checkpoint"));
    assert!(app.protected_user_question_key.is_some());

    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Install update?",
        vec![UserQuestionOption {
            label: "Update now".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan"));
    assert!(!text.contains("Plan Checkpoint"));
    assert!(!text.contains("Install update?"));
    assert!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .pending_live_question
            .is_some()
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Plan Checkpoint"));
    assert!(text.contains("Install update?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Update now");
}

#[test]
fn confirmation_waits_behind_visible_question_until_dismissed() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Choose the implementation path.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));

    app.confirmation = Some((
        "Abort all active workflow tasks?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));
    assert!(!text.contains("Abort all active workflow tasks?"));
    assert!(app.confirmation.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Choose the implementation path."));
    assert!(text.contains("Abort all active workflow tasks?"));
}

#[test]
fn visible_completion_result_waits_before_new_confirmation_and_question() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let answer = "# Latched Ask Result\n\nCompletion body remains visible.";
    let (completion_task_id, completion_task_dir) =
        write_completed_ask_task(&root, "ask", "latched completion", answer);
    let completion_task_key = seed_active_task_for_finished_task(
        &mut app,
        completion_task_id,
        completion_task_dir.clone(),
    );
    finish_task_ok(
        &mut app,
        completion_task_key,
        completion_task_id,
        completion_task_dir,
        TaskStatus::Completed,
    );
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Latched Ask Result"), "{text}");

    let (live_task_key, _) = seed_active_task_tab(&mut app, "live question");
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        live_task_key,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Live question should wait?",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.confirmation = Some((
        "Confirm should wait behind completion?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Latched Ask Result"), "{text}");
    assert!(
        !text.contains("Confirm should wait behind completion?"),
        "{text}"
    );
    assert!(!text.contains("Live question should wait?"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_completion_result_dialog().is_none());
    let text = render_to_text(&mut app, 120, 30);
    assert!(
        text.contains("Confirm should wait behind completion?"),
        "{text}"
    );
    assert!(!text.contains("Live question should wait?"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("Live question should wait?"), "{text}");
}

#[test]
fn live_question_priority_is_unchanged_when_no_checkpoint_is_protected() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    let ordinary = waiting_question_task_with_id(
        &root,
        None,
        "ordinary",
        "ask",
        "Persisted question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));

    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Live question?",
        vec![UserQuestionOption {
            label: "Answer live".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));
    assert!(!text.contains("Persisted question?"));
}

#[test]
fn confirmation_buttons_cancel_or_execute_pending_action() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.confirmation = Some((
        "Cancel this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    render_to_text(&mut app, 90, 20);
    let cancel = confirmation_button_hit(&app, ConfirmationButton::Cancel);
    let should_quit = app
        .handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                cancel.area.x,
                cancel.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(app.confirmation.is_none());

    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "confirm button apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));
    render_to_text(&mut app, 90, 20);
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);
    let should_quit = app
        .handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                confirm.area.x,
                confirm.area.y,
            ),
            &app_tx,
            &log_tx,
        )
        .unwrap();

    assert!(!should_quit);
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, crate::queue::QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_enter_and_escape_behaviors_remain() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());

    app.confirmation = Some((
        "Cancel this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    render_to_text(&mut app, 90, 20);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(app.confirmation.is_none());

    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "confirm enter apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));
    render_to_text(&mut app, 90, 20);
    let should_quit = app
        .handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    assert!(!should_quit);
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, crate::queue::QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_dialog_button_focus_right_enter_cancels_default_enter_confirms() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let confirm_task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, confirm_task_id, "confirm focused apply");

    app.confirmation = Some((
        "Apply focused default?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: confirm_task_id,
        },
    ));
    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Confirm).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == confirm_task_id))
    );

    let cancel_task_id = uuid::Uuid::new_v4();
    app.confirmation = Some((
        "Cancel focused action?".to_owned(),
        ConfirmAction::ApplyFinal {
            task_id: cancel_task_id,
        },
    ));
    render_to_buffer(&mut app, 90, 20);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Cancel).area,
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .all(|item| !matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == cancel_task_id))
    );
}

#[test]
fn confirmation_and_user_question_take_priority_over_step_failure_dialog() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let waiting = waiting_question_task_with_id(
        &root,
        None,
        "waiting question",
        "plan",
        "Answer first?",
        UserQuestionPresentation::Question,
        OffsetDateTime::now_utc() - time::Duration::seconds(10),
    );
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "priority failure",
        TaskStatus::Failed,
        &[("implement", Some("failure waits"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Failed);
    app.recent_tasks.push(waiting);
    app.confirmation = Some((
        "Confirm first?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Confirm first?"), "{text}");
    assert!(!text.contains("Step failed"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Answer first?"), "{text}");
    assert!(!text.contains("Step failed"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("failure waits"), "{text}");
}

#[test]
fn visible_step_failure_keeps_input_before_new_confirmation_and_question() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let reason = numbered_plan_lines(80).replace("plan body", "latched failure reason");
    let (failure_task_id, failure_task_dir) = write_step_error_task(
        &root,
        "latched failure",
        TaskStatus::Failed,
        &[("implement", Some(&reason))],
    );
    let failure_task_key =
        seed_active_task_for_finished_task(&mut app, failure_task_id, failure_task_dir.clone());
    finish_task_ok(
        &mut app,
        failure_task_key,
        failure_task_id,
        failure_task_dir,
        TaskStatus::Failed,
    );
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 120, 18);
    assert!(text.contains("Step failed"), "{text}");
    assert!(text.contains("latched failure reason line 001"), "{text}");
    let body = app
        .layout
        .step_failure_body_hit
        .clone()
        .expect("failure body hit");
    assert!(body.max_scroll > 0);

    let (live_task_key, _) = seed_active_task_tab(&mut app, "live question");
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        live_task_key,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Step-failure question should wait?",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.confirmation = Some((
        "Step-failure confirmation should wait?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));

    let text = render_to_text(&mut app, 120, 18);
    assert!(text.contains("Step failed"), "{text}");
    assert!(
        !text.contains("Step-failure confirmation should wait?"),
        "{text}"
    );
    assert!(
        !text.contains("Step-failure question should wait?"),
        "{text}"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let scroll_after_key = app
        .pending_step_failure_dialog()
        .map(|dialog| dialog.body_scroll)
        .unwrap_or(0);
    assert!(scroll_after_key > 0);
    assert!(app.confirmation.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_step_failure_dialog().is_none());
    let text = render_to_text(&mut app, 120, 18);
    assert!(
        text.contains("Step-failure confirmation should wait?"),
        "{text}"
    );
    assert!(
        !text.contains("Step-failure question should wait?"),
        "{text}"
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 120, 18);
    assert!(
        text.contains("Step-failure question should wait?"),
        "{text}"
    );
}

#[test]
fn confirmation_keyboard_accepts_immediately_before_first_render() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "immediate keyboard confirm apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_mouse_accepts_immediately_after_render() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let task_id = uuid::Uuid::new_v4();
    write_completed_task_with_final_patch(&root, task_id, "immediate mouse confirm apply");
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));

    render_to_buffer(&mut app, 90, 20);
    let confirm = confirmation_button_hit(&app, ConfirmationButton::Confirm);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            confirm.area.x,
            confirm.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn confirmation_focus_movement_and_cancel_are_immediate() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let task_id = uuid::Uuid::new_v4();
    app.confirmation = Some((
        "Apply after focus movement?".to_owned(),
        ConfirmAction::ApplyFinal { task_id },
    ));

    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Confirm).area,
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 90, 20);
    assert_button_focused(
        &buffer,
        &app,
        confirmation_button_hit(&app, ConfirmationButton::Cancel).area,
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.confirmation.is_none());
    assert!(
        app.queue_items
            .iter()
            .all(|item| !matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
}

#[test]
fn doctor_crash_delete_click_removes_file_row_and_warning_without_confirmation() {
    let (_temp, root) = temp_root();
    let crashes = forgra_root(&root).join("crashes");
    fs::create_dir_all(&crashes).unwrap();
    let now_ms = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    let crash_path = crashes.join(format!("{now_ms}-44.md"));
    fs::write(
        &crash_path,
        format!(
            "# Forgra Crash Report\n\n| Field | Value |\n| --- | --- |\n| Kind | panic |\n| Timestamp UTC | now |\n| Unix Millis | {now_ms} |\n| PID | 44 |\n| Summary | boom |\n",
        ),
    )
    .unwrap();
    let mut app = test_app(root.clone());
    assert!(app.crash_warning.is_some());
    app.doctor_pending = false;
    app.doctor_report = Some(DoctorReport {
        tools: Vec::new(),
        harnesses: Vec::new(),
        config_trust_warnings: Vec::new(),
        recent_crashes: vec![CrashSummary {
            path: crash_path.to_string(),
            timestamp_utc: "now".to_owned(),
            unix_ms: now_ms,
            pid: 44,
            kind: "panic".to_owned(),
            summary: "boom".to_owned(),
        }],
    });
    app.open_core_tab(MainView::Doctor);
    render_to_text(&mut app, 100, 24);
    let hit = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::DoctorCrashDelete(0))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));

    assert!(!crash_path.exists());
    assert!(
        app.doctor_report
            .as_ref()
            .unwrap()
            .recent_crashes
            .is_empty()
    );
    assert!(app.crash_warning.is_none());
    assert!(app.confirmation.is_none());
    assert_eq!(app.status_message.as_deref(), Some("crash report deleted"));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("none"), "{text}");
    assert!(!text.contains("boom"), "{text}");
}

#[test]
fn failed_git_dialog_never_offers_continue() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "git_failure",
        "publish",
        "Continue to skip this step",
        UserQuestionPresentation::Failure {
            step: "publish".into(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [100, 62, 100] {
            let text = render_to_text(&mut app, width, 30);
            assert!(!text.contains("Continue to skip"));
            assert_eq!(
                app.layout
                    .approval_button_hits
                    .iter()
                    .map(|h| h.button)
                    .collect::<Vec<_>>(),
                [ApprovalButton::Retry, ApprovalButton::Block]
            );
        }
        for key in [
            KeyCode::Char('c'),
            KeyCode::Char('C'),
            KeyCode::Char('a'),
            KeyCode::Char('A'),
            KeyCode::Right,
            KeyCode::Left,
        ] {
            app.handle_key(KeyEvent::new(key, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for ch in "retry feedback".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        assert!(render_to_text(&mut app, 100, 30).contains("retry feedback"));
    }
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
}

#[test]
fn failed_plan_dialog_never_offers_continue() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_failure",
        "plan",
        "Step 'plan' failed. Continue to skip this step, retry it, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "plan".into(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let question_path = pending_question_path(&run, "plan");
    let stored_before = fs::read(&question_path).unwrap();
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for width in [100, 62, 100] {
            let text = render_to_text(&mut app, width, 30);
            assert!(!text.contains("Continue to skip"), "{text}");
            assert!(!text.contains("[ Continue ]"), "{text}");
            assert!(text.contains("[ Retry ]"), "{text}");
            assert!(text.contains("[ Stop ]"), "{text}");
            assert_eq!(
                app.layout
                    .approval_button_hits
                    .iter()
                    .map(|h| h.button)
                    .collect::<Vec<_>>(),
                [ApprovalButton::Retry, ApprovalButton::Block]
            );
        }
        let dialog = app.pending_user_question_dialog().unwrap();
        assert!(dialog.failed_plan);
        assert!(!dialog.failed_git);
        assert_eq!(
            dialog.question,
            "Step 'plan' failed. Retry it or stop the workflow."
        );
        assert!(
            dialog
                .checkpoint_body
                .as_ref()
                .is_some_and(|body| matches!(body, CheckpointBody::Text(text) if text.contains("Retry it or stop the workflow") && !text.contains("Continue to skip")))
        );
        for key in [
            KeyCode::Char('c'),
            KeyCode::Char('C'),
            KeyCode::Char('a'),
            KeyCode::Char('A'),
            KeyCode::Right,
            KeyCode::Left,
        ] {
            app.handle_key(KeyEvent::new(key, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        }
    }
    assert_eq!(fs::read(&question_path).unwrap(), stored_before);
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for ch in "retry feedback".chars() {
            app.handle_key(
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        assert!(render_to_text(&mut app, 100, 30).contains("retry feedback"));
    }
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
}

#[test]
fn failed_replan_dialog_still_offers_use_original_plan() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "replan_failure",
        "replan",
        "Replan failed. Retry, Use original plan, or Stop.",
        UserQuestionPresentation::Failure {
            step: "replan".into(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("[ Use original plan ]"), "{text}");
    assert!(text.contains("[ Retry ]"), "{text}");
    assert!(text.contains("[ Stop ]"), "{text}");
    let dialog = app.pending_user_question_dialog().unwrap();
    assert!(!dialog.failed_plan);
    assert!(!dialog.failed_git);
}

#[test]
fn generic_failed_step_dialog_still_offers_continue() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "failure",
        "gate",
        "Step 'gate' failed. Continue to skip this step, retry it, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "gate".into(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("[ Continue ]"), "{text}");
    let dialog = app.pending_user_question_dialog().unwrap();
    assert!(!dialog.failed_plan);
    assert!(!dialog.failed_git);
}

#[test]
fn restored_blocked_failed_plan_shows_retry_blocked_wording_without_continue() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_failure",
        "plan",
        "Step 'plan' failed. Continue to skip this step, retry it, or stop the workflow.",
        UserQuestionPresentation::Failure {
            step: "plan".into(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::Blocked;
    metadata.worktree_recovery_error = Some("Saved checkout is locked".into());
    metadata
        .update_step("plan", |step| {
            step.status = crate::artifacts::StepStatus::Failed;
            step.error = Some("plan exploded".into());
        })
        .unwrap();
    store.replace_metadata(&metadata).unwrap();
    store.remove_question("plan").unwrap();
    let run = RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    };
    let dialog = TuiApp::prepare_question_dialog(
        &run,
        "plan",
        Some(
            &crate::task_runner::ActionableBlockedTaskRecovery::Checkpoint {
                step_id: "plan".into(),
                presentation: UserQuestionPresentation::Failure {
                    step: "plan".into(),
                },
            },
        ),
    )
    .unwrap();
    assert!(dialog.failed_plan);
    assert_eq!(
        dialog.question,
        "Step failed: plan exploded\nRetry it or keep the task blocked.\nWorktree recovery failed: Saved checkout is locked"
    );

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.recent_tasks = vec![run.clone()];
    let selection = TaskCardSelection::Recent(run.metadata.id);
    app.selected_task_card = Some(selection);
    click_dashboard_resume(&mut app, selection, &app_tx, &log_tx);
    let text = render_to_text(&mut app, 120, 34);
    assert!(text.contains("Retry it or keep the task blocked"), "{text}");
    assert!(text.contains("Worktree recovery failed:"), "{text}");
    assert!(text.contains("Saved checkout"), "{text}");
    assert!(!text.contains("[ Continue ]"), "{text}");
    assert_eq!(
        app.layout
            .approval_button_hits
            .iter()
            .map(|h| h.button)
            .collect::<Vec<_>>(),
        [ApprovalButton::Retry, ApprovalButton::Block]
    );
}
