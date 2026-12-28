use super::*;

#[test]
fn waiting_user_question_renders_dialog() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 0,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "presentation": UserQuestionPresentation::Question,
                "question": "Approve the generated plan?",
                "options": [
                    {"label": "Proceed", "description": "Continue the workflow."}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Question"));
    assert!(text.contains("Approve the generated plan?"));
    assert!(text.contains("> 1. Proceed: Continue the workflow."));
    assert!(!text.contains("①"));
    assert!(!text.contains("(1)"));
    assert!(text.contains("Proceed"));
    assert!(text.contains("Continue the workflow."));
    assert!(!text.contains("1-9 answer"));
    assert!(!text.contains("Enter"));
    assert!(!text.contains("Esc"));
    let tasks_heading = text_position(&buffer, "Tasks").unwrap();
    assert_eq!(buffer[tasks_heading].fg, app.palette.muted);
    assert!(buffer[tasks_heading].modifier.contains(Modifier::DIM));
    let title = text_position(&buffer, "Question").unwrap();
    assert_eq!(buffer[title].fg, app.palette.accent);
    assert!(buffer[title].modifier.contains(Modifier::BOLD));
    let question = text_position(&buffer, "Approve the generated plan?").unwrap();
    assert_eq!(buffer[question].fg, app.palette.accent);
    assert_ne!(buffer[question].bg, app.palette.composer_bg);
    assert!(buffer[question].modifier.contains(Modifier::BOLD));
    let marker = text_position(&buffer, "> 1.").unwrap();
    assert_eq!(buffer[marker].fg, app.palette.selection_bg);
    assert!(buffer[marker].modifier.contains(Modifier::BOLD));
    let number = text_position(&buffer, "1.").unwrap();
    assert_eq!(buffer[number].fg, app.palette.selection_bg);
    assert!(buffer[number].modifier.contains(Modifier::BOLD));
    let proceed = text_position(&buffer, "Proceed").unwrap();
    assert_eq!(buffer[proceed].fg, app.palette.selection_bg);
    assert_ne!(buffer[proceed].bg, app.palette.selection_bg);
    assert!(buffer[proceed].modifier.contains(Modifier::BOLD));
    let description = text_position(&buffer, "Continue the workflow.").unwrap();
    assert_eq!(buffer[description].fg, app.palette.selection_bg);
    assert!(buffer[description].modifier.contains(Modifier::BOLD));
    assert_eq!(app.layout.user_question_option_hits.len(), 1);
}

#[test]
fn persisted_codex_user_question_uses_first_line_as_title() {
    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "codex question",
        "plan",
        "Question 1/1\nFor staged rows, choose how to proceed.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    store
        .write_question(
            "plan",
            &serde_json::json!({
                "task_id": run.metadata.id,
                "step_id": "plan",
                "question": "Question 1/1\nFor staged rows, choose how to proceed.",
                "presentation": UserQuestionPresentation::Question,
                "question_kind": "codex_app_server_user_input",
                "options": [
                    {"label": "Proceed", "description": "Continue.", "recommended": true}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    run.metadata = store.read_metadata().unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Question 1/1"), "{text}");
    assert!(
        text.contains("For staged rows, choose how to proceed."),
        "{text}"
    );
    assert_eq!(text.matches("Question 1/1").count(), 1, "{text}");
}

#[test]
fn live_codex_user_question_uses_first_line_as_title() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "codex question");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.live_answer_sender = Some(answer_tx);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: "Question 1/1\nFor staged rows, choose how to proceed.".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "Proceed".to_owned(),
                        description: "Continue.".to_owned(),
                        recommended: true,
                    }],
                    kind: HarnessQuestionKind::CodexAppServerUserInput,
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Question 1/1"), "{text}");
    assert!(
        text.contains("For staged rows, choose how to proceed."),
        "{text}"
    );
    assert_eq!(text.matches("Question 1/1").count(), 1, "{text}");
}

#[test]
fn waiting_user_question_option_description_wraps_at_word_boundaries() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 0,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "presentation": UserQuestionPresentation::Question,
                "question": "Choose an implementation.",
                "options": [
                    {
                        "label": "Proceed",
                        "description": "alpha beta gamma delta epsilon UnbrokenWord tail"
                    }
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 60, 24);
    let marker = text_position(&buffer, "> 1. Proceed:").expect("option marker");
    let word = text_position(&buffer, "UnbrokenWord").expect("wrapped full word");

    assert!(word.1 > marker.1);
    assert!(app.layout.user_question_option_hits[0].area.height > 1);
    assert!(app.layout.user_question_option_hits[0].area.height <= 3);
}

#[test]
fn waiting_user_question_uses_second_line_for_long_descriptions() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 0,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "presentation": UserQuestionPresentation::Question,
                "question": "Choose an implementation.",
                "options": [
                    {
                        "label": "Proceed",
                        "description": "This description is intentionally long enough that it should move to a second row instead of crowding the option label."
                    }
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let buffer = render_to_buffer(&mut app, 80, 30);

    let marker = text_position(&buffer, "> 1. Proceed:").unwrap();
    let description = text_position(&buffer, "This description is intentionally").unwrap();
    assert_eq!(description.1, marker.1);
    assert!(description.0 > marker.0);
    let continuation = text_position(&buffer, "second row").unwrap();
    assert_eq!(continuation.1, marker.1 + 1);
    assert_eq!(buffer[description].fg, app.palette.selection_bg);
    assert_eq!(buffer[continuation].fg, app.palette.selection_bg);
    assert!(buffer[description].modifier.contains(Modifier::BOLD));
    assert!(buffer[continuation].modifier.contains(Modifier::BOLD));
    assert!(app.layout.user_question_option_hits[0].area.height >= 2);
}

#[test]
fn waiting_user_question_caps_description_rows_at_three() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 0,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "presentation": UserQuestionPresentation::Question,
                "question": "Choose an implementation.",
                "options": [
                    {
                        "label": "Proceed",
                        "description": "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty tail sentinel"
                    }
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    let text = render_to_text(&mut app, 64, 30);

    assert_eq!(app.layout.user_question_option_hits[0].area.height, 3);
    assert!(!text.contains("tail sentinel"), "{text}");
    assert!(text.contains('…'), "{text}");
}

#[test]
fn waiting_user_question_uses_numbered_option_markers_in_every_icon_mode() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("ask", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "confirm".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
        pending_question: None,
        attempts: 0,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_question(
            "confirm",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "confirm",
                "presentation": UserQuestionPresentation::Question,
                "question": "Approve?",
                "options": [
                    {"label": "Approve", "description": "Continue."}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    for mode in [IconMode::Ascii, IconMode::Unicode, IconMode::Nerd] {
        let mut app = test_app(root.clone());
        app.icon_mode = mode;
        app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
        let text = render_to_text(&mut app, 100, 30);

        assert!(text.contains("1."));
        assert!(!text.contains("(1)"));
        assert!(!text.contains("①"));
    }
}

#[test]
fn waiting_user_question_recommended_markers_follow_icon_mode() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "confirm",
        "Approve?",
        UserQuestionPresentation::Question,
        OffsetDateTime::now_utc(),
    );
    write_json(
        pending_question_path(&run, "confirm"),
        &serde_json::json!({
            "task_id": run.metadata.id,
            "step_id": "confirm",
            "question": "Approve?",
            "presentation": UserQuestionPresentation::Question,
            "options": [
                {"label": "Approve", "description": "Continue.", "recommended": true},
                {"label": "Retry", "description": "Try again.", "recommended": true},
                {"label": "Skip", "description": "Do not continue.", "recommended": false}
            ],
            "output_schema": {"type": "object"}
        }),
    )
    .unwrap();

    for (mode, expected_marker) in [
        (IconMode::Ascii, "*"),
        (IconMode::Unicode, "★"),
        (IconMode::Nerd, "★"),
    ] {
        let mut app = test_app(root.clone());
        app.icon_mode = mode;
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        let buffer = render_to_buffer(&mut app, 100, 30);
        let text = buffer_to_text(&buffer);

        assert!(
            text.contains(&format!("> 1. {expected_marker} Approve")),
            "{text}"
        );
        assert!(
            text.contains(&format!("2. {expected_marker} Retry")),
            "{text}"
        );
        assert!(text.contains("3.   Skip"), "{text}");

        let selected_marker = text_position(&buffer, &format!("> 1. {expected_marker}")).unwrap();
        let selected_star = (
            selected_marker.0 + UnicodeWidthStr::width("> 1. ") as u16,
            selected_marker.1,
        );
        assert_eq!(buffer[selected_star].fg, app.palette.selection_bg);
        assert!(buffer[selected_star].modifier.contains(Modifier::BOLD));

        let retry_marker = text_position(&buffer, &format!("2. {expected_marker} Retry")).unwrap();
        let retry_star = (
            retry_marker.0 + UnicodeWidthStr::width("2. ") as u16,
            retry_marker.1,
        );
        assert_eq!(buffer[retry_star].fg, app.palette.accent);
    }
}

#[test]
fn conflict_resolution_dialog_renders_body_and_only_continue_block_buttons() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Conflict Resolution"));
    assert!(text.contains("Summary"));
    assert!(text.contains("resolved README"));
    assert!(text.contains("Originally conflicted paths (1)"));
    assert!(text.contains("README.md"));
    assert!(text.contains("Git changes (1)"));
    assert!(text.contains("M  README.md"));
    assert!(!text.contains("Current git status --porcelain=v1"));
    assert!(text.contains("Git changes (1)  line stats unavailable"));
    assert!(text.contains("[ Continue ]"));
    assert!(text.contains("[ Stop ]"));
    assert!(!text.contains("[ Retry ]"));
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Continue && hit.area.width > 0)
    );
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Block && hit.area.width > 0)
    );
    assert!(
        !app.layout
            .approval_button_hits
            .iter()
            .any(|hit| hit.button == ApprovalButton::Retry)
    );
}

#[test]
fn conflict_resolution_dialog_renders_styled_status_rows_and_line_stats() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let artifact_path = run
        .metadata
        .step("git")
        .and_then(|step| {
            step.auxiliary_artifacts
                .iter()
                .rev()
                .find(|artifact| artifact.path.ends_with("conflict_resolution_result.json"))
        })
        .map(|artifact| run.task_dir.join(&artifact.path))
        .expect("conflict resolution artifact");
    write_json(
        &artifact_path,
        &json!({
            "summary": "## Outcome\n\n- **resolved** README with `code` and [details](#outcome)",
            "originally_conflicted_paths": ["**original**.md"],
            "status_porcelain": "M  README.md\nR  old.rs -> new.rs\n?? missing.rs\n",
            "file_line_stats": [
                {"path": "README.md", "deleted": 2, "added": 0, "modified": 3},
                {"path": "new.rs", "deleted": 0, "added": 1, "modified": 0}
            ]
        }),
    )
    .unwrap();

    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let _guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 110, 32);
    let text = buffer_to_text(&buffer);
    for label in [
        "Conflict Resolution",
        "Summary",
        "Outcome",
        "resolved README with code and details",
        "Originally conflicted paths (1)",
        "Git changes (3)  -2  +1  ~3  partial",
        "M  README.md",
        "R  old.rs -> new.rs",
        "?? missing.rs",
        "-2",
        "+1",
        "~3",
        "line stats unavailable",
    ] {
        assert!(text.contains(label), "{text}");
    }
    assert!(!text.contains("+0"));
    assert!(!text.contains("~0"));
    assert!(text.find("Git changes (3)") < text.find("Originally conflicted paths"));
    assert!(!text.contains("## Outcome"));
    assert!(
        buffer[text_position(&buffer, "resolved README").unwrap()]
            .modifier
            .contains(Modifier::BOLD)
    );
    let original = text_position(&buffer, "**original**.md").unwrap();
    assert_eq!(buffer[original].fg, app.palette.warning);

    let palette = app.palette;
    let heading_row = row_containing(&buffer, "Git changes (3)").expect("git heading row");
    let heading = text_position_in_row(&buffer, "Git changes (3)", heading_row).unwrap();
    assert_eq!(buffer[heading].fg, palette.accent);
    assert!(buffer[heading].modifier.contains(Modifier::BOLD));

    let modified_row = row_containing(&buffer, "M  README.md").expect("modified row");
    let status = text_position_in_row(&buffer, "M  README.md", modified_row).unwrap();
    assert_eq!(buffer[status].fg, palette.success);
    let path = text_position_in_row(&buffer, "README.md", modified_row).unwrap();
    assert_eq!(buffer[path].fg, palette.text);
    let deleted = text_position_in_row(&buffer, "-2", modified_row).unwrap();
    assert_eq!(buffer[deleted].fg, palette.error);
    let modified = text_position_in_row(&buffer, "~3", modified_row).unwrap();
    assert_eq!(buffer[modified].fg, palette.warning);

    let renamed_row = row_containing(&buffer, "R  old.rs -> new.rs").expect("renamed row");
    let renamed = text_position_in_row(&buffer, "R  old.rs -> new.rs", renamed_row).unwrap();
    assert_eq!(buffer[renamed].fg, palette.renamed);
    let added = text_position_in_row(&buffer, "+1", renamed_row).unwrap();
    assert_eq!(buffer[added].fg, palette.success);

    let missing_row = row_containing(&buffer, "?? missing.rs").expect("missing row");
    let untracked = text_position_in_row(&buffer, "??", missing_row).unwrap();
    assert_eq!(buffer[untracked].fg, palette.accent);
    let unavailable = text_position_in_row(&buffer, "line stats unavailable", missing_row).unwrap();
    assert_eq!(buffer[unavailable].fg, palette.muted);

    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    for width in [44, 110] {
        render_to_buffer(&mut app, width, 32);
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        let copy = take_test_clipboard_text().unwrap();
        assert!(
            copy.contains(
                "## Outcome\n\n- **resolved** README with `code` and [details](#outcome)"
            ),
            "{copy}"
        );
        assert!(copy.contains("R  old.rs -> new.rs"));
    }
}

#[test]
fn conflict_resolution_dialog_continue_resumes_and_block_blocks() {
    let (_accept_temp, accept_root) = temp_root();
    let accept_run = waiting_question_task_with_id(
        &accept_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let accept_store = ArtifactStore::find_from(&accept_root, accept_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(accept_root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(accept_run.metadata.id));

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

    let accepted = accept_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::Queued);
    assert_eq!(accepted.step("git").unwrap().status, StepStatus::Running);
    assert!(!accept_store.question_path("git").exists());
    assert!(
        accept_store
            .root()
            .join(
                &accepted
                    .latest_step_execution("git")
                    .expect("git execution")
                    .execution_dir
            )
            .join("conflict_resolution_continuation.json")
            .exists()
    );
    assert!(!app.active_tasks.is_empty());

    let (_block_temp, block_root) = temp_root();
    let block_run = waiting_question_task_with_id(
        &block_root,
        None,
        "checkpoint",
        "git",
        "Conflict resolution completed. Continue or stop the workflow.",
        UserQuestionPresentation::GitConflictResolution {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let block_store = ArtifactStore::find_from(&block_root, block_run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(block_run.metadata.id));

    render_to_buffer(&mut app, 100, 30);
    let block_hit = approval_button_hit(&app, ApprovalButton::Block);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            block_hit.area.x,
            block_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let blocked = block_store.read_metadata().unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert_eq!(blocked.step("git").unwrap().status, StepStatus::Blocked);
    assert!(!block_store.question_path("git").exists());
    assert_eq!(
        app.status_message.as_deref(),
        Some(format!("task {} blocked", block_run.metadata.id).as_str())
    );
}

#[test]
fn ordinary_user_question_preserves_block_action_words() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "ordinary question",
        "ask",
        "Should this harness question block the workflow or block the task?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("block the workflow"), "{text}");
    assert!(text.contains("block the task"), "{text}");
    assert!(!text.contains("stop the workflow"), "{text}");
    assert!(!text.contains("stop the task"), "{text}");
}

#[test]
fn completion_result_dialog_ctrl_a_copies_source_markdown() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let answer = "# Result\r\n\r\n- markdown bullet\r\n- second\r\n";
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Question", answer);
    // The artifact writer trims trailing whitespace. Exercise the exact bytes on disk.
    fs::write(task_dir.join("01-ask/output.md"), answer).unwrap();
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);

    take_test_clipboard_text();
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    render_to_text(&mut app, 160, 100);
    render_to_text(&mut app, 42, 16);
    render_to_text(&mut app, 200, 60);
    render_to_text(&mut app, 160, 100);
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(take_test_clipboard_text().as_deref(), Some(answer));
}

#[test]
fn visible_ordinary_question_stays_open_while_live_question_waits_until_dismissed() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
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
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));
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
    assert!(text.contains("Choose the implementation path."));
    assert!(!text.contains("Install update?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("Choose the implementation path."));
    assert!(text.contains("Install update?"));

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
}

#[test]
fn protected_ordinary_question_rerender_keeps_selection_visible() {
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
    write_json(
        pending_question_path(&ordinary, "ask"),
        &serde_json::json!({
            "task_id": ordinary.metadata.id,
            "step_id": "ask",
            "question": "Choose the implementation path.",
            "presentation": UserQuestionPresentation::Question,
            "options": [
                {"label": "First", "description": "Use the first path.", "recommended": true},
                {"label": "Second", "description": "Use the second path.", "recommended": false}
            ],
            "output_schema": {"type": "object"}
        }),
    )
    .unwrap();
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("> 1. ★ First"));
    assert!(app.protected_user_question_key.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("> 2.   Second"), "{text}");
    let selected_marker = text_position(&buffer, "> 2.").unwrap();
    assert_eq!(buffer[selected_marker].fg, app.palette.selection_bg);
}

#[test]
fn visible_live_question_stays_open_while_persisted_question_waits() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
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

    let persisted = waiting_question_task_with_id(
        &root,
        None,
        "persisted",
        "ask",
        "Persisted question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(persisted.metadata.id));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));
    assert!(!text.contains("Persisted question?"));
}

#[test]
fn same_step_live_question_waits_behind_visible_live_question() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First question?"));

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "Second answer".to_owned(),
                        description: String::new(),
                        recommended: true,
                    }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First question?"));
    assert!(!text.contains("Second question?"));
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        1
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let first_answer = answer_rx.try_recv().unwrap();
    assert_eq!(first_answer.answer["answer"], "First answer");

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Second question?"));
    assert!(!text.contains("First question?"));
}

#[test]
fn dismissed_live_question_promotes_queued_live_question() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First question?"));

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "Second answer".to_owned(),
                        description: String::new(),
                        recommended: true,
                    }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        1
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let text = render_to_text(&mut app, 100, 30);
    assert!(!text.contains("First question?"));
    assert!(text.contains("Second question?"));
    assert!(answer_rx.try_recv().is_err());
    assert_eq!(
        app.active_tasks
            .get(&task_key)
            .unwrap()
            .queued_live_questions
            .len(),
        0
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "Second answer");
}

#[test]
fn transient_overlays_are_cleared_and_not_reopened_while_question_is_protected() {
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

    app.command_palette = Some(CommandPalette {
        query: String::new(),
        selected: 0,
    });
    app.settings.popover = Some(SettingsPopover::Harness { selected: 0 });
    app.composer.popover = Some(ComposerPopover::Mode { selected: 0 });
    app.composer.slash_completion = Some(SlashCommandCompletion { selected: 0 });

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Choose the implementation path."));
    assert!(app.command_palette.is_none());
    assert!(app.settings.popover.is_none());
    assert!(app.composer.popover.is_none());
    assert!(app.composer.slash_completion.is_none());

    app.handle_key(
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.command_palette.is_none());
}

#[test]
fn selected_run_changes_do_not_replace_protected_question_dialog() {
    let (_temp, root) = temp_root();
    let first = waiting_question_task_with_id(
        &root,
        None,
        "first",
        "ask",
        "First selected question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let second = waiting_question_task_with_id(
        &root,
        None,
        "second",
        "ask",
        "Second selected question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
    );
    let mut app = test_app(root);
    app.recent_tasks = vec![first.clone(), second.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(first.metadata.id));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First selected question?"));

    app.selected_task_card = Some(TaskCardSelection::Recent(second.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("First selected question?"));
    assert!(!text.contains("Second selected question?"));
}

#[test]
fn protected_question_footer_reports_waiting_question_count_when_idle() {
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
        "Choose the implementation path.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(ordinary.metadata.id));
    let _ = render_to_text(&mut app, 100, 30);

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

    let _ = render_to_text(&mut app, 100, 30);
    assert_eq!(
        app.footer_message(),
        Some(("1 user question waiting".to_owned(), FooterTone::Warning))
    );

    app.status_message = Some("explicit status".to_owned());
    assert_eq!(
        app.footer_message(),
        Some(("explicit status".to_owned(), FooterTone::Success))
    );
}

#[test]
fn protected_live_question_footer_does_not_count_persisted_copy_as_waiter() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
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
    assert!(app.protected_user_question_key.is_some());

    let persisted = waiting_question_task_with_id(
        &root,
        Some(task_id),
        "live",
        "plan",
        "Live question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Live question?"));
    assert_eq!(app.protected_user_question_waiter_count(), 0);
    assert_ne!(
        app.footer_message(),
        Some(("1 user question waiting".to_owned(), FooterTone::Warning))
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(answer_rx.try_recv().unwrap().selected_index, 0);
    assert!(app.pending_user_question_dialog().is_none());
    app.resume_selected_dashboard_task(&app_tx);
    assert!(app.pending_user_question_dialog().is_none());
    assert!(answer_rx.try_recv().is_err());

    let store = ArtifactStore::open(&root, task_id).unwrap();
    let question: serde_json::Value = read_json(pending_question_path(&persisted, "plan")).unwrap();
    store.write_question("plan", &question).unwrap();
    app.refresh_tasks();
    assert!(app.pending_user_question_dialog().is_some());
}

#[test]
fn protected_workflow_question_key_prefers_live_dialog_over_persisted_copy() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "live");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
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
    let _persisted = waiting_question_task_with_id(
        &root,
        Some(task_id),
        "live",
        "plan",
        "Persisted question?",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.protected_user_question_key = Some(UserQuestionKey::question(task_id, "plan"));

    let dialog = app
        .protected_user_question_dialog()
        .expect("protected dialog");

    assert_eq!(dialog.question, "Live question?");
    assert_eq!(dialog.live_task_key, Some(task_key));
}

#[test]
fn non_failed_run_finish_with_stale_step_error_does_not_show_step_failure_dialog() {
    for status in [TaskStatus::Blocked, TaskStatus::Stopped] {
        let (_temp, root) = temp_root();
        let mut app = test_app(root.clone());
        let (task_id, task_dir) = write_step_error_task(
            &root,
            "stale step error",
            status,
            &[("review", Some("stale review failure"))],
        );
        let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

        finish_task_ok(&mut app, task_key, task_id, task_dir, status);
        show_dashboard_for_modal(&mut app);
        let text = render_to_text(&mut app, 120, 32);

        assert!(app.pending_step_failure_dialog().is_none());
        assert!(!text.contains("Step failed"), "{text}");
        assert!(!text.contains("stale review failure"), "{text}");
    }
}

#[test]
fn run_finished_error_text_alone_does_not_suppress_step_failure_dialog() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_id, task_dir) = write_step_error_task(
        &root,
        "ordinary abort error",
        TaskStatus::Failed,
        &[("implement", Some("ordinary step error"))],
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir);

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Err("aborted by user".to_owned()),
    }));

    assert!(app.pending_step_failure_dialog().is_some());
}

#[tokio::test]
async fn completed_ask_run_enqueues_and_renders_markdown_result_dialog() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root.clone());
    let answer = "# Result Heading\n\n- markdown bullet\n- second point";
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "ask".into(),
        vec![FakeAction::text(answer.into())],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());
    let runner = TaskRunner::new(crate::workflows::built_in_registry().unwrap(), adapters);
    let outcome = runner
        .start(
            "ask",
            WorkflowInput {
                user_prompt: "Explain the diff".into(),
                target: root.clone(),
                input: None,
                image_attachments: vec![],
            },
            1,
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, TaskStatus::Completed);
    assert_eq!(fake.calls(), ["ask"]);
    assert!(outcome.task_dir.join("01-ask/output.md").exists());
    let (task_id, task_dir) = (outcome.task_id, outcome.task_dir);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx.clone());
    {
        let _guard = super::super::guarded_fs::forbid_io();
        finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
        assert!(app.completion_result_dialogs.is_empty());
    }
    while !app.pending_finishes.is_empty() {
        let message = tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let _guard = super::super::guarded_fs::forbid_io();
        app.handle_tui_message_with_sender(message, &tx);
    }
    assert_eq!(app.completion_result_dialogs.len(), 1);
    let mut owner = app
        .recent_task(task_id)
        .cloned()
        .expect("completed Ask task");
    owner.metadata.updated_at = OffsetDateTime::UNIX_EPOCH + time::Duration::days(1_000_000);
    let filler = (0..5)
        .map(|index| {
            dashboard_recent_task(&root, &format!("filler {index}"), TaskStatus::Completed)
        })
        .collect::<Vec<_>>();
    let unrelated_task_id = filler[0].metadata.id;
    app.recent_tasks = filler;
    app.recent_tasks.push(owner);
    app.selected_task_card = Some(TaskCardSelection::Recent(unrelated_task_id));
    app.icon_mode = IconMode::Ascii;
    show_dashboard_for_modal(&mut app);
    let buffer = render_to_buffer(&mut app, 520, 40);
    let owner_card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
        )
    });
    let unrelated_card = main_hit(&app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                if *id == unrelated_task_id
        )
    });
    let body = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .expect("completion result body");
    let text = buffer_area_text(&buffer, body.dialog_area);

    assert_eq!(app.completion_result_dialogs.len(), 1);
    assert_eq!(
        app.selected_task_card,
        Some(TaskCardSelection::Recent(task_id))
    );
    assert_eq!(
        buffer[(owner_card.area.x, owner_card.area.y)].fg,
        app.palette.success
    );
    assert!(
        !buffer[(owner_card.area.x, owner_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );
    assert!(
        buffer[(unrelated_card.area.x, unrelated_card.area.y)]
            .modifier
            .contains(Modifier::DIM)
    );
    assert!(
        text_position_in_row(&buffer, "Ask", body.dialog_area.y).is_some(),
        "{text}"
    );
    assert!(!text.contains("Ask result"), "{text}");
    assert!(!text.contains("Explain the diff"), "{text}");
    assert!(text.contains("Result Heading"), "{text}");
    assert!(text.contains("markdown bullet"), "{text}");
    assert!(text.contains("[ Open run ]"), "{text}");
    assert!(text.contains("[ Continue ]"), "{text}");
    assert!(text.contains("[ Close ]"), "{text}");
    assert_eq!(body.dialog_area.y, owner_card.area.bottom() + 2);
    assert_dashboard_connector_below(&buffer, owner_card.area, "^|");
    assert_ne!(
        body.dialog_area,
        centered_rect(
            body.dialog_area.width,
            body.dialog_area.height,
            Rect::new(0, 0, 520, 40)
        )
    );
}

#[test]
fn completion_result_dialog_short_markdown_fits_without_scroll() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let answer = "# Short result\n\n- first bullet\n- second bullet";
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Short result", answer);
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        render_to_buffer(&mut app, 160, 100);
        let body = app.layout.completion_result_body_hit.as_ref().unwrap();
        assert_eq!(body.dialog_area.width, 144);
        assert_eq!(body.dialog_area.height as usize, body.row_count + 6);
        assert_eq!(body.max_scroll, 0);
    }
    render_to_buffer(&mut app, 100, 16);
    let body = app
        .layout
        .completion_result_body_hit
        .as_ref()
        .expect("completion body");

    assert!(body.row_count > 2, "rendered rows: {}", body.row_count);
    assert!(
        body.viewport_height as usize >= body.row_count,
        "viewport: {}, rendered rows: {}",
        body.viewport_height,
        body.row_count
    );
    assert_eq!(body.scroll, 0);
    assert_eq!(body.max_scroll, 0);
    assert!(!app.layout.completion_result_button_hits.is_empty());
    let bottom_border_y = body
        .dialog_area
        .y
        .saturating_add(body.dialog_area.height)
        .saturating_sub(1);
    for button in &app.layout.completion_result_button_hits {
        assert!(point_in_rect(
            button.area.x,
            button.area.y,
            body.dialog_area
        ));
        assert_eq!(
            button.area.y,
            body.content_area
                .y
                .saturating_add(body.content_area.height)
                .saturating_add(1)
        );
        assert_eq!(bottom_border_y, button.area.y.saturating_add(2));
    }
}

#[test]
fn portrait_ask_result_reflows_and_restores_the_passage_and_controls_without_io() {
    let (_temp, root) = temp_root();
    let answer = (0..120)
        .map(|n| format!("Paragraph {n} {}", "wrapped ".repeat(15)))
        .collect::<Vec<_>>()
        .join("\n\n");
    let (id, dir) = write_completed_ask_task(&root, "ask", "Question", &answer);
    let mut app = test_app(root);
    let key = seed_active_task_for_finished_task(&mut app, id, dir.clone());
    finish_task_ok(&mut app, key, id, dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 160, 100);
    app.handle_completion_result_dialog_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    let buffer = render_to_buffer(&mut app, 160, 100);
    let hit = app.layout.completion_result_body_hit.as_ref().unwrap();
    assert_eq!(hit.dialog_area.width, 144);
    assert!(hit.scroll > 0);
    let passage = buffer_area_text(&buffer, hit.text_area);
    let rows = hit.row_count;
    render_to_buffer(&mut app, 110, 40);
    let narrow = app.layout.completion_result_body_hit.as_ref().unwrap();
    assert!(narrow.row_count > rows);
    let buffer = render_to_buffer(&mut app, 160, 100);
    let restored = app.layout.completion_result_body_hit.as_ref().unwrap();
    // A generated blank line can reflow onto the start of its paragraph.
    let visible = buffer_area_text(&buffer, restored.text_area);
    assert_eq!(
        visible.trim_start().lines().next(),
        passage.trim_start().lines().next()
    );
    assert_eq!(app.layout.completion_result_button_hits.len(), 3);
    let close = completion_result_button_hit(&app, CompletionResultDialogButton::Close).area;
    assert_eq!(buffer_area_text(&buffer, close), "[ Close ]");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.x,
        close.y,
    ));
    assert!(app.pending_completion_result_dialog().is_none());
}

#[test]
fn completed_stale_research_run_does_not_open_markdown_result_dialog() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_id, task_dir) = write_completed_markdown_result_task(
        &root,
        "research",
        "research",
        "Map the issue",
        "# Research\n\nHistorical result.\n",
    );
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);

    assert!(app.completion_result_dialogs.is_empty());
    assert!(app.pending_completion_result_dialog().is_none());
}

#[test]
fn completion_result_dialog_escape_and_close_click_dismiss_it() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_id, task_dir) = write_completed_ask_task(&root, "ask", "Esc question", "# Answer");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);

    render_to_text(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_completion_result_dialog().is_none());

    let (task_id, task_dir) =
        write_completed_ask_task(&root, "ask", "Close click question", "# Answer");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());
    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 24);
    let close = completion_result_button_hit(&app, CompletionResultDialogButton::Close);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));

    assert!(app.pending_completion_result_dialog().is_none());
}

#[test]
fn completion_result_dialog_button_focus_right_enter_closes_default_enter_opens_output() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (open_task_id, open_task_dir) =
        write_completed_ask_task(&root, "ask", "Open focused result", "# Result");
    let task_key =
        seed_active_task_for_finished_task(&mut app, open_task_id, open_task_dir.clone());
    finish_task_ok(
        &mut app,
        task_key,
        open_task_id,
        open_task_dir,
        TaskStatus::Completed,
    );
    show_dashboard_for_modal(&mut app);

    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        completion_result_button_hit(&app, CompletionResultDialogButton::OpenRun).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_completion_result_dialog().is_none());
    let tab_id = app.active_tab_id().expect("active task output tab");
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == open_task_id
    ));
    assert!(state.expanded_steps.contains("exec:1"));
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { step_id, path, .. })
            if step_id == "ask" && path.ends_with("output.md")
    ));

    let (close_task_id, _) =
        write_completed_ask_task(&root, "ask", "Close focused result", "# Result");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(close_task_id);
    show_dashboard_for_modal(&mut app);
    render_to_buffer(&mut app, 100, 24);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 24);
    assert_button_focused(
        &buffer,
        &app,
        completion_result_button_hit(&app, CompletionResultDialogButton::Close).area,
    );
    assert_eq!(
        app.focused_completion_result_dialog_button(),
        CompletionResultDialogButton::Close
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.pending_completion_result_dialog().is_none());
    assert!(!matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == close_task_id
    ));
}

#[test]
fn non_ask_completed_tasks_do_not_show_completion_result_dialog() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (task_id, task_dir) =
        write_completed_ask_task(&root, "plan_implement_review", "No dialog", "# Answer");
    let task_key = seed_active_task_for_finished_task(&mut app, task_id, task_dir.clone());

    finish_task_ok(&mut app, task_key, task_id, task_dir, TaskStatus::Completed);
    let text = render_to_text(&mut app, 100, 24);

    assert!(app.pending_completion_result_dialog().is_none());
    assert!(!text.contains("Ask result"), "{text}");
}

#[tokio::test(flavor = "current_thread")]
async fn persisted_user_question_notes_are_saved_and_resume_is_queued_synchronously() {
    check_saved_answer_resume(0);
    check_saved_answer_resume(1);
}

#[test]
fn persisted_codex_question_rejects_delayed_answer_after_cli_advances_batch() {
    for refresh in [false, true] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "persisted Codex batch",
            "ask",
            "Choose an option.",
            UserQuestionPresentation::Question,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let id = run.metadata.id;
        let store = ArtifactStore::find_from(&root, id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        let step = Step::ask_user::<serde_json::Value>("ask", "Choose an option.", vec![]).unwrap();
        metadata.set_test_graph(
            WorkflowGraph::builder()
                .steps([step])
                .final_step("ask")
                .build()
                .unwrap(),
        );
        store.replace_metadata(&metadata).unwrap();
        let options = json!([
            {"label":"First","recommended":true},
            {"label":"Second","recommended":false}
        ]);
        // Identical question text and options still describe distinct decisions.
        store
            .write_question(
                "ask",
                &json!({
                    "task_id": id,
                    "step_id": "ask",
                    "question": "Choose an option.",
                    "presentation": UserQuestionPresentation::Question,
                    "question_kind": "codex_app_server_user_input",
                    "options": options,
                    "remaining": [{
                        "question":"Choose an option.",
                        "kind":"codex_app_server_user_input",
                        "options": options
                    }],
                    "output_schema": {}
                }),
            )
            .unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        render_to_text(&mut app, 100, 30);
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let deadline = app.pending_user_question_submission_deadline().unwrap();
        crate::task_runner::answer_user_step(&root, id, "ask", json!({"answer":"First"})).unwrap();
        if refresh {
            app.refresh_tasks();
            render_to_text(&mut app, 100, 30);
        }
        app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap();
        assert!(app.pending_user_question_submission.is_none());
        assert_eq!(store.step_user_answers("ask").unwrap().len(), 1);
        assert_eq!(
            store.read_metadata().unwrap().status,
            TaskStatus::WaitingForUser
        );
        assert!(app.pending_user_question_dialog().is_some());
        assert!(app.active_tasks.is_empty());
    }
}

#[test]
fn persisted_user_question_non_default_answer_waits_for_feedback_deadline() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "persisted question",
        "ask",
        "Choose an option.",
        UserQuestionPresentation::Question,
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let step = Step::ask_user::<serde_json::Value>("ask", "Choose an option.", Vec::new()).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([step])
        .final_step("ask")
        .build()
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.set_test_graph(graph);
    store.replace_metadata(&metadata).unwrap();
    store
        .write_question(
            "ask",
            &json!({
                "task_id": metadata.id,
                "step_id": "ask",
                "question": "Choose an option.",
                "presentation": UserQuestionPresentation::Question,
                "options": [
                    {"label": "Proceed", "description": "", "recommended": true},
                    {"label": "Wait", "description": "", "recommended": false}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(store.question_path("ask").exists());
    assert!(app.pending_user_question_dialog().is_some());
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed persisted answer")
        .deadline;
    app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
        .unwrap();

    let metadata = store.read_metadata().unwrap();
    let artifact = metadata
        .step("ask")
        .and_then(|step| step.artifact.as_deref())
        .expect("completed answer artifact");
    let answer: serde_json::Value = read_json(store.root().join(artifact)).unwrap();
    assert_eq!(answer["answer"], "Wait");
    assert!(app.pending_user_question_dialog().is_none());
    assert!(app.pending_user_question_submission.is_none());
}

#[test]
fn gated_modal_keeps_non_modal_overlays_visible() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft".to_owned();
    app.composer.caret_epoch = Instant::now() + Duration::from_secs(60);
    app.confirmation = Some((
        "Apply this?".to_owned(),
        ConfirmAction::QuitAfterAbortAllTasks,
    ));
    app.command_palette = Some(CommandPalette {
        query: "settings".to_owned(),
        selected: 0,
    });

    let text = render_to_text(&mut app, 100, 28);

    assert!(text.contains("[!] Confirmation waiting"), "{text}");
    assert!(text.contains("Settings"), "{text}");
    assert!(!text.contains("[ Confirm ]"), "{text}");
    assert!(app.layout.confirmation_button_hits.is_empty());
    assert!(app.layout.composer_dialog_notice_hit.is_some());
    popover_hit(&app, |kind| {
        matches!(kind, PopoverHitKind::CommandPaletteEntry(0))
    });
}

#[test]
fn modal_notice_labels_cover_representative_modal_types() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft".to_owned();

    let (task_key, _) = seed_active_task_tab(&mut app, "question");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Question waiting".to_owned())
    );
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .pending_live_question
        .as_mut()
        .unwrap()
        .kind = HarnessQuestionKind::CodexAppServerApproval;
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Approval waiting".to_owned())
    );
    app.active_tasks.remove(&task_key);

    let (task_id, _) = write_step_error_task(
        &root,
        "failure",
        TaskStatus::Failed,
        &[("implement", Some("failed"))],
    );
    app.refresh_tasks();
    app.enqueue_step_failure_dialog_for_task(task_id);
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Step failure waiting".to_owned())
    );
    app.step_failure_dialogs.clear();

    let (task_id, _) = write_completed_ask_task(&root, "ask", "Question", "# Answer");
    app.refresh_tasks();
    app.enqueue_completion_result_dialog_for_task(task_id);
    assert_eq!(
        app.modal_dialog_notice().map(|notice| notice.label()),
        Some("Completion waiting".to_owned())
    );
}

#[test]
fn modal_notice_is_right_aligned_clickable_and_stable_when_icon_blinks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    app.open_core_tab(MainView::Settings);
    app.composer.prompt = "draft".to_owned();
    app.confirmation = Some(("Confirm?".to_owned(), ConfirmAction::QuitAfterAbortAllTasks));
    app.composer.caret_epoch =
        Instant::now() - COMPOSER_CARET_BLINK_INTERVAL - Duration::from_millis(50);

    let notice_label = "Confirmation waiting";
    let label_offset = "[!] ".width() as u16;

    let first = render_to_buffer(&mut app, 90, 18);
    let first_text = buffer_to_text(&first);
    let first_hit = app.layout.composer_dialog_notice_hit.expect("notice hit");
    let composer = app.layout.composer.expect("composer area");
    let first_label_x = first_hit.x.saturating_add(label_offset);

    assert!(first_text.contains(notice_label), "{first_text}");
    assert!(
        !first_text.contains("[!] Confirmation waiting"),
        "{first_text}"
    );
    assert_eq!(first_hit.right(), app.layout.composer_toggle.unwrap().x);
    assert_eq!(
        app.layout.composer_toggle.unwrap().right(),
        composer.right()
    );
    assert!(first_text.contains("Composer · Draft"));
    assert!(first_hit.width <= composer.width);
    assert!(app.layout.composer_control_hits.iter().all(|hit| {
        hit.x_end < first_hit.x || hit.x_start >= first_hit.x.saturating_add(first_hit.width)
    }));
    assert_eq!(first[(first_label_x, first_hit.y)].symbol(), "C");
    for x in first_label_x..first_label_x.saturating_add(notice_label.width() as u16) {
        assert_eq!(first[(x, first_hit.y)].fg, app.palette.muted);
    }

    app.composer.caret_epoch = Instant::now();
    let second = render_to_buffer(&mut app, 90, 18);
    let second_text = buffer_to_text(&second);
    let second_hit = app
        .layout
        .composer_dialog_notice_hit
        .expect("notice hit after blink");

    assert_eq!(first_hit, second_hit);
    assert!(second_text.contains(notice_label), "{second_text}");
    assert!(
        second_text.contains("[!] Confirmation waiting"),
        "{second_text}"
    );
    assert_eq!(second[(first_label_x, second_hit.y)].symbol(), "C");
    for x in first_label_x..first_label_x.saturating_add(notice_label.width() as u16) {
        assert_eq!(second[(x, second_hit.y)].fg, app.palette.warning);
    }
    for buffer in [&first, &second] {
        for x in composer.x..composer.right() {
            assert_eq!(
                buffer[(x, first_hit.y)].bg,
                app.palette.composer_bg,
                "header background at x={x}"
            );
        }
    }
}

#[test]
fn live_user_question_keyboard_choice_submits_before_first_render() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Proceed");
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn live_user_question_mouse_choice_submits_immediately() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let buffer = render_to_buffer(&mut app, 100, 30);
    assert!(buffer_to_text(&buffer).contains("Choose."));

    let option = app.layout.user_question_option_hits[0].area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), option.x, option.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "Proceed");
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn promoted_queued_user_question_accepts_input_immediately() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "review".to_owned(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "Second answer".to_owned(),
                        description: String::new(),
                        recommended: true,
                    }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));

    render_to_buffer(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        answer_rx.try_recv().unwrap().answer["answer"],
        "First answer"
    );

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Second question?"));
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        answer_rx.try_recv().unwrap().answer["answer"],
        "Second answer"
    );
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn live_user_question_repeated_same_step_reopens_dialog() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "First question?",
        vec![UserQuestionOption {
            label: "First answer".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    show_dashboard_for_modal(&mut app);
    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = answer_rx.try_recv().unwrap();
    assert!(app.pending_user_question_dialog().is_none());

    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                batch: HarnessUserQuestion {
                    explain: None,
                    question: "Second question?".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "Second answer".to_owned(),
                        description: String::new(),
                        recommended: true,
                    }],
                    kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));

    let dialog = app
        .pending_user_question_dialog()
        .expect("second live question dialog");
    assert_eq!(dialog.question, "Second question?");
    assert_eq!(dialog.options[0].label, "Second answer");
    assert!(
        !app.dismissed_user_questions
            .contains(&UserQuestionKey::question(task_id, "plan"))
    );
}

#[test]
fn dismissed_live_question_does_not_hide_next_question_on_same_or_different_step() {
    for step in ["plan", "review"] {
        let (_temp, root) = temp_root();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        let (task_key, _) = seed_active_task_tab(&mut app, "test");
        let task_id = uuid::Uuid::new_v4();
        let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
        seed_live_user_question(
            &mut app,
            task_key,
            task_id,
            answer_tx,
            "First question?",
            vec![UserQuestionOption {
                label: "First answer".to_owned(),
                description: String::new(),
                recommended: true,
            }],
        );
        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains("First question?"));
        app.user_question_state
            .as_mut()
            .unwrap()
            .notes
            .insert_str_at_cursor("first draft");

        app.handle_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(app.pending_user_question_dialog().is_none());

        app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
            task_key,
            event: crate::task_runner::TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                    step_id: step.to_owned(),
                    batch: HarnessUserQuestion {
                        explain: None,
                        question: "Second question?".to_owned(),
                        options: vec![UserQuestionOption {
                            label: "Second answer".to_owned(),
                            description: String::new(),
                            recommended: true,
                        }],
                        kind: crate::harness_adapters::HarnessQuestionKind::Clarification,
                        restored_indices: Vec::new(),
                    }
                    .into(),
                },
            ),
        }));

        let dialog = app
            .pending_user_question_dialog()
            .unwrap_or_else(|| panic!("missing next question for {step}"));
        assert_eq!(dialog.step_id, step);
        assert_eq!(dialog.question, "Second question?");
        assert_eq!(dialog.options[0].label, "Second answer");
        assert!(
            app.ensure_user_question_state(&dialog)
                .notes
                .text
                .is_empty()
        );
        assert_eq!(
            app.active_tasks
                .get(&task_key)
                .unwrap()
                .queued_live_questions
                .len(),
            0
        );
    }
}

#[test]
fn live_user_question_arrow_selection_and_enter_submit_selected_option() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![
            UserQuestionOption {
                label: "First".to_owned(),
                description: "Use the first path.".to_owned(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Second".to_owned(),
                description: "Use the second path.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(1)
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(0)
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_rx.try_recv().is_err());
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed live answer")
        .deadline;
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("> 2."), "{text}");
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(1)
    );
    assert!(
        app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
            .unwrap()
    );
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "Second");
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn live_user_question_reopened_draft_selection_becomes_immediate_default() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![
            UserQuestionOption {
                label: "First".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Second".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let key = UserQuestionKey::question(task_id, "plan");
    app.restore_dismissed_user_question(&key);
    render_to_text(&mut app, 100, 30);

    let state = app.user_question_state.as_ref().expect("restored draft");
    assert_eq!(state.selected_option, 1);
    assert_eq!(state.initial_selected_option, 1);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_submission.is_none());
    assert_eq!(answer_rx.try_recv().unwrap().selected_index, 1);
}

#[test]
fn live_user_question_styles_standalone_answers_alongside_described_choices() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let (answer_tx, _answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        uuid::Uuid::new_v4(),
        answer_tx,
        "Choose a path.",
        vec![
            UserQuestionOption {
                label: "Proceed".to_owned(),
                description: "Continue the workflow.".to_owned(),
                recommended: false,
            },
            UserQuestionOption {
                label: "Review the proposed changes with the team before scheduling deployment."
                    .to_owned(),
                description: "tab to add notes".to_owned(),
                recommended: true,
            },
        ],
    );

    let buffer = render_to_buffer(&mut app, 60, 30);
    let marker = text_position(&buffer, "2. ★").unwrap();
    assert_eq!(buffer[marker].fg, app.palette.warning);
    assert!(buffer[marker].modifier.contains(Modifier::BOLD));
    let star = text_position(&buffer, "★ Review").unwrap();
    assert_eq!(buffer[star].fg, app.palette.accent);
    let first = text_position(&buffer, "Review the proposed").unwrap();
    let wrapped = text_position(&buffer, "deployment.").unwrap();
    assert!(wrapped.1 > first.1);
    for position in [first, wrapped] {
        assert_eq!(buffer[position].fg, app.palette.text);
        assert!(!buffer[position].modifier.contains(Modifier::BOLD));
    }

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 60, 30);
    let label = text_position(&buffer, "Proceed:").unwrap();
    let description = text_position(&buffer, "Continue the workflow.").unwrap();
    assert_eq!(buffer[label].fg, app.palette.warning);
    assert_eq!(buffer[description].fg, app.palette.text);
    for position in [marker, star, first, wrapped] {
        assert_eq!(buffer[position].fg, app.palette.selection_bg);
        assert!(buffer[position].modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn live_user_question_strips_codex_footer_from_description_display_and_payload() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![UserQuestionOption {
            label: "Proceed".to_owned(),
            description:
                "Continue the workflow. tab to add notes | enter to submit answer | esc to interrupt"
                    .to_owned(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 110, 30);
    assert!(text.contains("Proceed: Continue the workflow."));
    assert!(!text.contains("tab to add notes"));
    assert!(!text.contains("enter to submit answer"));

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["description"], "Continue the workflow.");
}

#[test]
fn live_user_question_strips_codex_footer_from_label_display_and_payload() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![UserQuestionOption {
            label: "None of the aboveOptionally, add details in notes (tab).".to_owned(),
            description: String::new(),
            recommended: true,
        }],
    );

    let text = render_to_text(&mut app, 110, 30);
    assert!(text.contains("None of the above"));
    assert!(!text.contains("Optionally"));
    assert!(!text.contains("notes (tab)"));

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "None of the above");
}

#[test]
fn live_user_question_recommended_suffix_strips_label_and_infers_marker() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose a path.",
        vec![UserQuestionOption {
            label: "Proceed (rEcOmMeNdEd)".to_owned(),
            description: "Continue the workflow.".to_owned(),
            recommended: false,
        }],
    );

    let text = render_to_text(&mut app, 110, 30);
    assert!(
        text.contains("> 1. ★ Proceed: Continue the workflow."),
        "{text}"
    );
    assert!(!text.contains("(rEcOmMeNdEd)"), "{text}");

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.answer["answer"], "Proceed");
}

#[test]
fn live_user_question_none_of_the_above_collects_optional_notes() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: "Add your own answer.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(answer_rx.try_recv().is_err());
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.editing_notes)
    );
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Details (optional)"));
    assert!(text.contains("Add details or press Enter to submit without them."));
    for ch in "custom".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert_eq!(answer.answer["notes"], "custom");
    assert_eq!(answer.notes.as_deref(), Some("custom"));
}

#[test]
fn live_user_question_notes_cursor_inserts_at_moved_position_and_sets_backend_caret() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "abcd".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let state = app.user_question_state.as_ref().unwrap();
    assert_eq!(state.notes.text, "abcXd");
    assert_eq!(state.notes.cursor, "abcX".len());
    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 30);
    let prefixed_notes = text_position(&buffer, "> abcXd").expect("prefixed notes text");
    let label = text_position(&buffer, "Details (optional)").expect("notes label");
    assert_eq!(prefixed_notes.1, label.1.saturating_add(2));
    let notes = text_position(&buffer, "abcXd").expect("notes text");
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (notes.0.saturating_add("abcX".len() as u16), notes.1)
    );
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn live_user_question_none_of_the_above_shift_enter_submits_multiline_notes() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "first".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "second".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert_eq!(answer.answer["notes"], "first\nsecond");
    assert_eq!(answer.notes.as_deref(), Some("first\nsecond"));
}

#[test]
fn live_user_question_notes_paste_preserves_multiline_without_submitting() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_paste("first\r\nsecond\té\u{7}").unwrap();

    let state = app.user_question_state.as_ref().unwrap();
    assert!(state.editing_notes);
    assert_eq!(state.notes.text, "first\nsecond\té");
    assert_eq!(state.notes.cursor, "first\nsecond\té".len());
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn live_user_question_none_of_the_above_submits_without_notes() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: "Add your own answer.".to_owned(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_rx.try_recv().unwrap();
    assert_eq!(answer.selected_index, 1);
    assert_eq!(answer.answer["answer"], "None of the above");
    assert!(answer.answer.get("notes").is_none());
    assert_eq!(answer.notes, None);
}

#[test]
fn live_user_question_escape_dismisses_details_and_preserves_draft() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Pick one.",
        vec![
            UserQuestionOption {
                label: "Use default".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "draft detail".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    for _ in 0.."detail".len() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.notes.cursor == "draft ".len())
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_rx.try_recv().is_err());
    assert!(app.pending_user_question_dialog().is_none());
    assert!(
        app.dismissed_user_questions
            .contains(&UserQuestionKey::question(task_id, "plan"))
    );

    app.composer.prompt = "keep my draft".into();
    click_dashboard_resume(
        &mut app,
        TaskCardSelection::Active(task_key),
        &app_tx,
        &log_tx,
    );
    let text = render_to_text(&mut app, 100, 30);

    assert_eq!(app.composer.prompt, "keep my draft");
    assert!(app.confirmation.is_none());
    assert!(text.contains("> 2."));
    assert!(text.contains("Question"));
    assert!(!text.contains("Details (optional)"));
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Details (optional)"));
    assert!(text.contains("Up/Down select") && !text.contains("Esc dismiss"));
    assert!(text.contains("draft detail"));
    assert!(app.user_question_state.as_ref().is_some_and(|state| {
        state.selected_option == 1
            && state.editing_notes
            && state.notes.text == "draft detail"
            && state.notes.cursor == "draft ".len()
    }));
    for ch in "saved ".chars() {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.notes.text == "draft saved detail")
    );
}

#[test]
fn live_user_question_mouse_clicks_regular_and_none_options() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![
            UserQuestionOption {
                label: "Proceed".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    let none_hit = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 1)
        .cloned()
        .expect("none option hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            none_hit.area.x,
            none_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(answer_rx.try_recv().is_err());
    assert!(
        app.user_question_state
            .as_ref()
            .is_some_and(|state| state.editing_notes && state.selected_option == 1)
    );

    let (_temp2, root2) = temp_root();
    let (mut app2, app_tx2, log_tx2) = test_app_with_channels(root2);
    let (task_key2, _) = seed_active_task_tab(&mut app2, "test");
    let task_id2 = uuid::Uuid::new_v4();
    let (answer_tx2, mut answer_rx2) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app2,
        task_key2,
        task_id2,
        answer_tx2,
        "Choose.",
        vec![
            UserQuestionOption {
                label: "Proceed".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "None of the above".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );
    render_to_text(&mut app2, 100, 30);
    let proceed_hit = app2
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 0)
        .cloned()
        .expect("regular option hit");
    app2.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            proceed_hit.area.x,
            proceed_hit.area.y,
        ),
        &app_tx2,
        &log_tx2,
    )
    .unwrap();
    let answer = answer_rx2.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Proceed");
}

#[test]
fn live_user_question_mouse_click_delays_non_default_and_locks_input() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Choose.",
        vec![
            UserQuestionOption {
                label: "Proceed".to_owned(),
                description: String::new(),
                recommended: true,
            },
            UserQuestionOption {
                label: "Wait".to_owned(),
                description: String::new(),
                recommended: false,
            },
        ],
    );

    render_to_text(&mut app, 100, 30);
    let wait_hit = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 1)
        .cloned()
        .expect("non-default option hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            wait_hit.area.x,
            wait_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(answer_rx.try_recv().is_err());
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(1)
    );
    let deadline = app
        .pending_user_question_submission
        .as_ref()
        .expect("delayed mouse answer")
        .deadline;
    let proceed_hit = app
        .layout
        .user_question_option_hits
        .iter()
        .find(|hit| hit.option_index == 0)
        .cloned()
        .expect("default option hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            proceed_hit.area.x,
            proceed_hit.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.user_question_state
            .as_ref()
            .map(|state| state.selected_option),
        Some(1)
    );

    app.service_pending_user_question_submission(deadline, &app_tx, &log_tx)
        .unwrap();
    assert_eq!(answer_rx.try_recv().unwrap().selected_index, 1);
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn warning_appears_outside_git() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);

    let text = render_to_text(&mut app, 90, 20);
    assert!(text.contains("Not inside a git repository"));
}

#[test]
fn refresh_queue_defers_codex_trust_warning_scrub_while_queue_worker_active() {
    let (_temp, root) = temp_root();
    init_git_repo(&root);
    write_forgra_config(
        &root,
        r#"{
            "harness_profiles": {
                "danger": {
                    "harness": "codex",
                    "approval_policy": "full_access"
                }
            },
            "roles": {
                "plan": "danger"
            }
        }"#,
    );
    let config = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    let warning = crate::codex_trust::evaluate_codex_trust(&root, &config)
        .unwrap()
        .role_warning(HarnessRole::WorkflowPlan)
        .unwrap();
    crate::codex_trust::trust_codex_profile(&root, &config, "danger").unwrap();
    let store = QueueStore::new(root.clone());
    let mut item = test_queue_item("apply");
    item.status = QueueItemStatus::Succeeded;
    item.phase = QueuePhase::Completed;
    item.warnings = vec![warning.clone()];
    let item_id = item.id;
    store.write_item(&item).unwrap();
    let mut app = test_app(root.clone());

    app.queue_worker_active = true;
    app.refresh_queue();

    assert_eq!(
        store.read_item(item_id).unwrap().warnings,
        std::slice::from_ref(&warning)
    );
    assert_eq!(app.queue_items[0].warnings, std::slice::from_ref(&warning));

    app.queue_worker_active = false;
    app.refresh_queue();

    assert!(store.read_item(item_id).unwrap().warnings.is_empty());
    assert!(app.queue_items[0].warnings.is_empty());
}

#[test]
fn model_picker_provider_warnings_reach_workflow_and_role_entries() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let mut report = onboarding_harness_report(true, true);
    for h in &mut report.harnesses {
        h.auth = "sign in with codex login".into();
    }
    app.doctor_report = Some(report);
    app.fresh_catalogs.push(HarnessKind::Codex);
    app.composer.interactive_harness = InteractiveHarness::Codex;
    for entries in [
        app.composer_model_entries(),
        app.settings_model_entries(HarnessRole::Git),
    ] {
        assert!(
            entries
                .iter()
                .any(|entry| entry.label.starts_with("(codex login)"))
        );
        assert!(entries.iter().all(|entry| !entry.label.contains("fresh")));
    }
    let custom = picker_entries_for_models(HarnessKind::Codex, vec![], ["custom".into()]);
    let entries = app.with_model_status(&app.model_catalog, HarnessKind::Codex, None, custom);
    assert!(
        entries
            .last()
            .unwrap()
            .label
            .starts_with("(saved, codex login)")
    );
    let workflow = &app.composer.workflow_id;
    let graph = app.workflow_graph_for_id(workflow).unwrap();
    let git = graph.step("git").unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    let other = app.state_dir.join("other");
    app.workflow_target_git_root = Some(other.clone());
    let fallback = app.workflow_model_entries_for_step(workflow, git);
    assert!(
        fallback
            .iter()
            .any(|e| !e.value.is_empty() && e.label.starts_with("(built-in,"))
    );
    app.workflow_target_settings_cache = Some(CachedWorkflowTargetSettings {
        root: other,
        config: Default::default(),
        catalog: HarnessCatalog {
            harnesses: BTreeMap::from([(
                HarnessKind::Codex,
                crate::harness_catalog::parse_codex_debug_models(r#"[{"id":"external"}]"#).unwrap(),
            )]),
        },
    });
    let external = app.workflow_model_entries_for_step(workflow, git);
    assert!(
        external
            .iter()
            .any(|e| e.value == "external" && e.label.starts_with("(cached,"))
    );
    for entries in [
        app.workflow_model_entries_for_step(workflow, graph.step("git").unwrap()),
        app.settings_model_entries(HarnessRole::Git),
    ] {
        assert!(!entries.is_empty());
        for entry in entries {
            assert!(entry.label.contains("codex login"));
            assert!(!entry.value.contains("codex login"));
        }
    }
}

#[test]
fn portrait_review_stays_by_the_card_when_five_checklist_rows_fit() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact": "high", "issue": "review line\n".repeat(12)}]}),
    );
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let question = app.pending_user_question_dialog().unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for height in [100, 80, 100] {
        let mut terminal = Terminal::new(TestBackend::new(160, height)).unwrap();
        let card_area = Rect::new(0, 0, 120, height - 13);
        terminal
            .draw(|frame| {
                let hits = render_approval_dialog(
                    frame,
                    frame.area(),
                    &question,
                    ApprovalDialogRenderOptions {
                        images: None,
                        feedback: None,
                        state: None,
                        reading: &mut DialogReading::default(),
                        selection: None,
                        has_active_tasks: false,
                        palette: app.palette,
                        icon_mode: app.icon_mode,
                        anchor: Some(DialogAnchor {
                            card_area,
                            task_card: true,
                            connector_style: Default::default(),
                            ownership_arrow: true,
                            subtask_indicator: None,
                        }),
                        focused_button: None,
                    },
                );
                let hit = hits.approval_body.unwrap();
                if height == 100 {
                    assert_eq!(hit.dialog_area, Rect::new(0, 89, 144, 11));
                    assert_eq!(hit.viewport_height, 5);
                    assert!(hit.max_scroll > 0);
                } else {
                    assert_eq!(hit.dialog_area, centered_rect(102, 18, frame.area()));
                    assert_eq!(hit.max_scroll, 0);
                }
                assert_eq!(hits.approval_buttons.len(), 3);
                for button in hits.approval_buttons {
                    assert_eq!(button.area.intersection(hit.dialog_area), button.area);
                }
            })
            .unwrap();
    }
}

#[test]
fn adaptive_card_dialogs_anchor_and_keep_filtered_details() {
    for audit in [false, true] {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        let task = dashboard_recent_task(&root, "ask", TaskStatus::Completed);
        let task_id = task.metadata.id;
        app.recent_tasks = vec![task];
        let details = "long details ".repeat(900);
        if audit {
            app.audit_findings_dialogs.push_back(AuditFindingsDialog {
                summary_task_id: task_id,
                target: root,
                workflow_id: "ask".into(),
                options: TaskOptions::default(),
                summary: details,
                empty_message: None,
                min_severity: None,
                findings: vec![audit_finding_item("Fix race", "high", "Queue", "Fix")],
                gaps: Vec::new(),
                filter: AuditCardFilter::Actionable,
                selected: 0,
                selected_action: AuditFindingAction::Backlog,
                scroll: 10,
            });
        } else {
            let mut item = feature_suggestion_item("Keep", &details, 90, "Source");
            item.suggestion.evidence[0].url = Some("https://example.com".into());
            app.feature_suggestions_dialogs
                .push_back(FeatureSuggestionsDialog {
                    task_id,
                    features: vec![feature_suggestion_item("Hide", "Local", 80, "Local"), item],
                    filter: FeatureSuggestionFilter::All,
                    selected: 1,
                    scroll: 10,
                });
        }
        show_dashboard_for_modal(&mut app);
        let _guard = super::super::guarded_fs::forbid_io();
        for expected in [10, if audit { 10 } else { 9 }, 10] {
            let buffer = render_to_buffer(&mut app, 120, 32);
            let card = main_hit(&app, |kind| {
                matches!(
                    kind,
                    MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id
                )
            });
            assert_dashboard_connector_below(&buffer, card.area, "↑│");
            let scroll = if audit {
                app.audit_findings_dialogs[0].scroll
            } else {
                app.feature_suggestions_dialogs[0].scroll
            };
            assert_eq!(scroll, expected);
            app.handle_key(
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
        }
        for _ in 0..2 {
            let buffer = render_to_buffer(&mut app, 160, 100);
            let hit = if audit {
                app.layout.audit_findings_body_hit.as_ref()
            } else {
                app.layout.feature_suggestions_body_hit.as_ref()
            }
            .unwrap();
            assert_eq!(hit.dialog_area.width, 144);
            let card = main_hit(
                &app,
                |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == task_id),
            );
            assert_dashboard_connector_below(&buffer, card.area, "↑│");
        }
    }
}

#[test]
fn dialog_text_box_wrap_keeps_cursor_on_continuation_inside_final_grapheme() {
    let mut terminal = Terminal::new(TestBackend::new(16, 8)).unwrap();
    let area = Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 5, 3);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let palette = ThemePalette::default();
    for text in ["abc👩‍💻", "abcde\u{301}"] {
        let mut edit = DialogTextEditState::new();
        edit.insert_str_at_cursor(text);
        edit.move_cursor_left();
        let view = dialog_text_viewport_at(text, 5, edit.cursor);
        assert_eq!((view.cursor_row, view.cursor_col), (1, 0), "{text:?}");
        assert_eq!(view.rows[0], text);
        edit.caret_epoch = Instant::now() + Duration::from_secs(60);
        terminal
            .draw(|frame| {
                let target = render_dialog_text_box(frame, area, &edit, None, palette);
                frame.set_cursor_position(target.unwrap());
            })
            .unwrap();
        assert_eq!(
            terminal.backend().cursor_position(),
            Position::new(x, area.y + 1)
        );
        assert_eq!(edit.text, text);
    }
}

#[test]
fn dialog_text_box_wrap_places_backend_cursor_after_a_full_row() {
    let mut edit = DialogTextEditState::new();
    let mut terminal = Terminal::new(TestBackend::new(16, 8)).unwrap();
    let area = Rect::new(2, 1, COMPOSER_PROMPT_PREFIX_WIDTH as u16 + 5, 3);
    let x = area.x + COMPOSER_PROMPT_PREFIX_WIDTH as u16;
    let palette = ThemePalette::default();
    for (text, row) in [
        ("abcde", 1),
        ("abcde ", 1),
        ("abcde\n", 1),
        ("abcde\n\n", 2),
        ("abcde\n12345", 2),
    ] {
        edit.text = text.to_owned();
        edit.cursor = text.len();
        edit.caret_epoch = Instant::now() + Duration::from_secs(60);
        terminal
            .draw(|frame| {
                let target = render_dialog_text_box(frame, area, &edit, None, palette);
                frame.set_cursor_position(target.unwrap());
            })
            .unwrap();
        let backend = terminal.backend();
        assert_eq!(backend.cursor_position(), Position::new(x, area.y + row));
        assert_eq!(buffer_row_text(backend.buffer(), area.y, x, 5), "abcde");
        assert_eq!(edit.text, text);
    }
}

#[test]
fn warnings_panel_close_dismisses_single_warning_and_reclaims_space() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    app.git_warning = Some("Git unavailable".to_owned());

    let buffer = render_to_buffer(&mut app, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Warnings"), "{text}");
    assert!(text.contains("Git unavailable"), "{text}");
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    assert_eq!(buffer_area_text(&buffer, close.area), "[ Close ]");
    assert_eq!(close.area.y, row_containing(&buffer, "Warnings").unwrap());
    assert_eq!(buffer[(close.area.x, close.area.y)].fg, app.palette.accent);
    let tasks_row = row_containing(&buffer, "Tasks").unwrap();
    assert_eq!(app.layout.warning_close_hits.len(), 1);
    assert_eq!(app.layout.warning_close_hits[0].warnings.len(), 1);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 100, 24);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Warnings"), "{text}");
    assert_eq!(row_containing(&buffer, "Tasks").unwrap(), tasks_row - 3);
    assert!(app.layout.warning_close_hits.is_empty());
    assert_eq!(app.git_warning.as_deref(), Some("Git unavailable"));
}

#[test]
fn warnings_panel_overflow_counts_and_successive_dismissals() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    app.queue_warning = Some("Queue blocked at a1b2c3d4".to_owned());
    app.git_warning = Some("Git unavailable".to_owned());
    app.config_warning = Some("Config unavailable".to_owned());
    app.backlog_warning = Some("Backlog unavailable".to_owned());
    app.crash_warning = Some("Recent crash reports".to_owned());
    app.worktree_warning = Some("Worktree unavailable".to_owned());

    let buffer = render_to_buffer(&mut app, 160, 34);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Warnings (4 of 6)"), "{text}");
    let top = row_containing(&buffer, "Warnings (4 of 6)").unwrap();
    assert_eq!(row_containing(&buffer, "Queue blocked"), Some(top + 1));
    assert_eq!(row_containing(&buffer, "Git unavailable"), Some(top + 2));
    assert_eq!(row_containing(&buffer, "Config unavailable"), Some(top + 3));
    assert_eq!(
        row_containing(&buffer, "Backlog unavailable"),
        Some(top + 4)
    );
    assert!(!text.contains("Recent crash reports"), "{text}");
    assert!(!text.contains("Worktree unavailable"), "{text}");
    let tasks_row = row_containing(&buffer, "Tasks").unwrap();
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    let visible = app.layout.warning_close_hits[0].warnings.clone();
    assert_eq!(visible.len(), 4);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 160, 34);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Warnings ("), "{text}");
    assert!(text.contains("Warnings"), "{text}");
    let top = row_containing(&buffer, "Warnings").unwrap();
    assert_eq!(
        row_containing(&buffer, "Recent crash reports"),
        Some(top + 1)
    );
    assert_eq!(
        row_containing(&buffer, "Worktree unavailable"),
        Some(top + 2)
    );
    for dismissed in [
        "Queue blocked",
        "Git unavailable",
        "Config unavailable",
        "Backlog unavailable",
    ] {
        assert!(
            row_containing(&buffer, dismissed).is_none_or(|row| row < top || row > top + 2),
            "{dismissed}: {text}"
        );
    }
    assert_eq!(row_containing(&buffer, "Tasks").unwrap(), tasks_row - 2);

    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
    let buffer = render_to_buffer(&mut app, 160, 34);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Warnings"), "{text}");
    assert!(!text.contains("Recent crash reports"), "{text}");
    assert!(!text.contains("Worktree unavailable"), "{text}");
    assert_eq!(row_containing(&buffer, "Tasks").unwrap(), tasks_row - 6);
    assert!(app.layout.warning_close_hits.is_empty());
    assert!(app.crash_warning.is_some());
    assert!(app.worktree_warning.is_some());
}

#[test]
fn warnings_panel_shared_dismissal_across_views_and_split_panes() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    app.queue_warning = Some("Queue blocked at a1b2c3d4".to_owned());
    app.git_warning = Some("Git unavailable".to_owned());
    app.config_warning = Some("Config unavailable".to_owned());
    app.ui_state_warning = Some("State unavailable".to_owned());
    app.notifications.warning = Some("Notifications unavailable".to_owned());
    app.project_warning = Some("Project unavailable".to_owned());

    app.open_core_tab(MainView::Dashboard);
    app.open_core_tab(MainView::ArchivedTasks);
    render_to_text(&mut app, 180, 34);
    app.split_active_pane_right();
    let _ = render_to_buffer(&mut app, 180, 34);
    assert_eq!(app.layout.warning_close_hits.len(), 2);
    let dashboard_hit = app
        .layout
        .warning_close_hits
        .iter()
        .find(|hit| hit.pane_id != app.active_pane_id)
        .cloned()
        .unwrap();
    assert_eq!(
        dashboard_hit
            .warnings
            .iter()
            .map(|warning| warning.source)
            .collect::<Vec<_>>(),
        vec![
            WarningSource::Queue,
            WarningSource::Git,
            WarningSource::Config,
            WarningSource::UiState,
        ]
    );
    let active_pane = app.active_pane_id;
    let active_tab = app.active_pane_tab_id();
    let focus = app.focus_pane;

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        dashboard_hit.area.x,
        dashboard_hit.area.y,
    ));
    assert_eq!(app.active_pane_id, active_pane);
    assert_eq!(app.active_pane_tab_id(), active_tab);
    assert_eq!(app.focus_pane, focus);

    let buffer = render_to_buffer(&mut app, 180, 34);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("Queue blocked"), "{text}");
    assert!(!text.contains("Git unavailable"), "{text}");
    assert_eq!(text.matches("Config unavailable").count(), 1, "{text}");
    assert!(!text.contains("State unavailable"), "{text}");
    assert_eq!(
        text.matches("Notifications unavailable").count(),
        2,
        "{text}"
    );
    assert_eq!(text.matches("Project unavailable").count(), 2, "{text}");

    app.open_core_tab(MainView::Charts);
    for view in [
        MainView::Dashboard,
        MainView::ArchivedTasks,
        MainView::Charts,
        MainView::Queue,
        MainView::Doctor,
        MainView::Settings,
    ] {
        app.open_core_tab(view);
        let text = render_to_text(&mut app, 180, 34);
        assert!(
            text.contains("Notifications unavailable"),
            "{view:?}: {text}"
        );
        assert!(text.contains("Project unavailable"), "{view:?}: {text}");
        for hit in &app.layout.warning_close_hits {
            for warning in &hit.warnings {
                assert!(
                    matches!(
                        warning.source,
                        WarningSource::Notifications | WarningSource::Project
                    ),
                    "{view:?}: {:?}",
                    warning.source
                );
            }
        }
    }
}

#[test]
fn warnings_panel_background_refreshes_changes_clears_and_fresh_sessions() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    clear_panel_warnings(&mut app);
    app.model_catalog_warning = Some("Catalog old".to_owned());
    app.model_catalog_local_warning = Some("Catalog old".to_owned());
    render_to_text(&mut app, 120, 28);
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
    assert!(!render_to_text(&mut app, 120, 28).contains("Warnings"));
    assert!(app.layout.warning_close_hits.is_empty());

    let refresh = |app: &mut TuiApp, warnings: Vec<String>| {
        let catalog = app.model_catalog.clone();
        app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::ModelCatalog(
            CatalogRefresh {
                muse: None,
                fresh: Vec::new(),
                catalog,
                local_warnings: warnings.clone(),
                outcomes: Vec::new(),
                warnings,
            },
        )));
    };
    refresh(&mut app, vec!["Catalog old".to_owned()]);
    assert_eq!(
        app.dismissed_warnings
            .get(&WarningSource::ModelCatalog)
            .map(String::as_str),
        Some("Catalog old")
    );
    let text = render_to_text(&mut app, 120, 28);
    assert!(!text.contains("Warnings"), "{text}");
    assert!(app.layout.warning_close_hits.is_empty());

    refresh(&mut app, vec!["Catalog new".to_owned()]);
    assert!(
        !app.dismissed_warnings
            .contains_key(&WarningSource::ModelCatalog)
    );
    let text = render_to_text(&mut app, 120, 28);
    assert!(text.contains("Warnings"), "{text}");
    assert!(text.contains("Catalog new"), "{text}");
    assert_eq!(
        app.layout.warning_close_hits[0].warnings[0].message,
        "Catalog new"
    );

    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
    let text = render_to_text(&mut app, 120, 28);
    assert!(!text.contains("Warnings"), "{text}");
    assert!(app.layout.warning_close_hits.is_empty());
    refresh(&mut app, Vec::new());
    assert!(
        !app.dismissed_warnings
            .contains_key(&WarningSource::ModelCatalog)
    );
    refresh(&mut app, vec!["Catalog old".to_owned()]);
    let text = render_to_text(&mut app, 120, 28);
    assert!(text.contains("Warnings"), "{text}");
    assert!(text.contains("Catalog old"), "{text}");

    let mut fresh = test_app(root);
    clear_panel_warnings(&mut fresh);
    fresh.model_catalog_warning = Some("Catalog old".to_owned());
    fresh.model_catalog_local_warning = Some("Catalog old".to_owned());
    let text = render_to_text(&mut fresh, 120, 28);
    assert!(text.contains("Warnings"), "{text}");
    assert!(text.contains("Catalog old"), "{text}");
}

#[test]
fn warnings_panel_narrow_layouts_button_boundaries_and_stale_clicks() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    app.git_warning = Some("Git unavailable".to_owned());

    let render_panel = |app: &mut TuiApp, width: u16| -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width + 4, 20)).unwrap();
        app.layout = UiLayout::default();
        terminal
            .draw(|frame| {
                app.render_dashboard_for_view(
                    frame,
                    Rect::new(2, 2, width, 14),
                    1,
                    1,
                    MainView::Dashboard,
                    true,
                );
            })
            .unwrap();
        terminal.backend().buffer().clone()
    };

    let buffer = render_panel(&mut app, 19);
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    assert_eq!(buffer_area_text(&buffer, close.area), "[ Close ]");

    let buffer = render_panel(&mut app, 18);
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    assert_eq!(buffer_area_text(&buffer, close.area), "[x]");
    assert!(!buffer_to_text(&buffer).contains("[ Close ]"));

    let buffer = render_panel(&mut app, 12);
    assert!(!buffer_to_text(&buffer).contains("[x]"));
    assert!(buffer_to_text(&buffer).contains("Warnings"));
    assert!(app.layout.warning_close_hits.is_empty());
    assert!(
        !app.layout
            .main_content_hits
            .iter()
            .any(|hit| matches!(hit.kind, MainContentHitKind::WarningClose))
    );

    clear_panel_warnings(&mut app);
    app.queue_warning = Some("Queue blocked at a1b2c3d4".to_owned());
    app.git_warning = Some("Git unavailable".to_owned());
    app.config_warning = Some("Config unavailable".to_owned());
    app.backlog_warning = Some("Backlog unavailable".to_owned());
    app.crash_warning = Some("Recent crash reports".to_owned());
    app.worktree_warning = Some("Worktree unavailable".to_owned());
    let buffer = render_panel(&mut app, 24);
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    assert_eq!(buffer_area_text(&buffer, close.area), "[x]");
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Warnings (4 of 6)"), "{text}");
    let buffer = render_panel(&mut app, 16);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Warnings"), "{text}");
    assert!(!text.contains("Warnings ("), "{text}");
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    assert_eq!(buffer_area_text(&buffer, close.area), "[x]");

    clear_panel_warnings(&mut app);
    app.git_warning = Some("Git unavailable".to_owned());
    let _ = render_to_buffer(&mut app, 100, 24);
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    for (column, row) in [
        (close.area.x - 1, close.area.y),
        (close.area.right(), close.area.y),
        (close.area.x, close.area.y - 1),
    ] {
        app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), column, row));
        assert!(app.dismissed_warnings.is_empty());
    }
    app.git_warning = Some("Git new".to_owned());
    app.backlog_warning = Some("Backlog new".to_owned());
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Git new"), "{text}");
    assert!(text.contains("Backlog new"), "{text}");
    assert!(app.dismissed_warnings.is_empty());
}

#[test]
fn warnings_panel_close_preserves_focus_draft_shortcuts_and_status_warnings() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_panel_warnings(&mut app);
    app.git_warning = Some("Git unavailable".to_owned());
    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 120, 28);

    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.dismissed_warnings.is_empty());
    assert!(render_to_text(&mut app, 120, 28).contains("Git unavailable"));

    app.focus_pane = FocusPane::Composer;
    app.composer.focus = ComposerFocus::Prompt;
    app.composer.prompt = "keep this draft".to_owned();
    let active_pane = app.active_pane_id;
    let active_tab = app.active_tab_id();
    let _ = render_to_buffer(&mut app, 120, 28);
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));

    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.prompt, "keep this draft");
    assert_eq!(app.active_pane_id, active_pane);
    assert_eq!(app.active_tab_id(), active_tab);
    assert_eq!(app.pane_tree.leaf_count(), 1);
    assert!(
        app.footer_message()
            .is_some_and(|(message, _)| message == "Git unavailable")
    );
    assert_eq!(app.git_warning.as_deref(), Some("Git unavailable"));
    assert!(!render_to_text(&mut app, 120, 28).contains("Warnings"));
}

#[test]
fn warnings_panel_close_preserves_queue_and_doctor_actions() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    app.queue_warning = Some("⚠ Queue blocked at a1b2c3d4".to_owned());
    app.crash_warning = Some("Recent crash reports: 1 in the last 7 days".to_owned());
    render_to_text(&mut app, 160, 34);
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    let queue = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });
    let doctor = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenDoctor)
    });
    assert_ne!(close.area.y, queue.area.y);
    assert_ne!(close.area.y, doctor.area.y);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        doctor.area.x,
        doctor.area.y,
    ));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Doctor))
    ));
    assert!(app.crash_warning.is_some());
    assert!(app.dismissed_warnings.is_empty());

    app.open_core_tab(MainView::Dashboard);
    render_to_text(&mut app, 160, 34);
    let queue = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningOpenQueue)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        queue.area.x,
        queue.area.y,
    ));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Core(MainView::Queue))
    ));
    assert!(app.queue_warning.is_some());
    assert!(app.dismissed_warnings.is_empty());
}

#[test]
fn warnings_panel_close_renders_without_io_cold_and_warm() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_panel_warnings(&mut app);
    app.queue_warning = Some("Queue blocked at a1b2c3d4".to_owned());
    app.git_warning = Some("Git unavailable".to_owned());
    app.config_warning = Some("Config unavailable".to_owned());
    app.backlog_warning = Some("Backlog unavailable".to_owned());
    app.crash_warning = Some("Recent crash reports".to_owned());
    app.worktree_warning = Some("Worktree unavailable".to_owned());

    let guard = super::super::guarded_fs::forbid_io();
    let cold = render_to_buffer(&mut app, 140, 34);
    let cold_text = buffer_to_text(&cold);
    assert!(cold_text.contains("Warnings (4 of 6)"), "{cold_text}");
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    assert_eq!(buffer_area_text(&cold, close.area), "[ Close ]");

    let warm = render_to_buffer(&mut app, 140, 34);
    let warm_text = buffer_to_text(&warm);
    assert!(warm_text.contains("Warnings (4 of 6)"), "{warm_text}");
    let close = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::WarningClose)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        close.area.x,
        close.area.y,
    ));
    let dismissed = render_to_buffer(&mut app, 140, 34);
    let dismissed_text = buffer_to_text(&dismissed);
    assert!(!dismissed_text.contains("Warnings ("), "{dismissed_text}");
    assert!(dismissed_text.contains("Recent crash reports"));
    assert!(dismissed_text.contains("Worktree unavailable"));
    drop(guard);
}

#[test]
fn queue_finished_with_busy_lock_does_not_report_drained_or_warning() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);

    app.handle_tui_message(TuiMessage::QueueFinished {
        result: Ok(QueueDrainReport {
            processed: 0,
            blocked: None,
            busy: Some(QueueDrainBusy {
                lock_path: Utf8PathBuf::from(".forgra/queue/drain.lock"),
                pid: Some(123),
                started_at: None,
                age: Some("1s".to_owned()),
                diagnostic: "pid 123, age 1s".to_owned(),
            }),
            reworked_task_ids: Vec::new(),
        }),
    });

    assert_eq!(
        app.status_message.as_deref(),
        Some("queue already running: pid 123, age 1s")
    );
    assert_ne!(app.status_message.as_deref(), Some("queue drained"));
    assert!(app.queue_warning.is_none());
}

#[test]
fn applying_run_behind_blocked_sync_surfaces_queue_warning() {
    let (_temp, root) = temp_git_root();
    let task_id = uuid::Uuid::new_v4();
    write_task_with_id(&root, task_id, "blocked-apply", TaskStatus::Completed);
    fs::write(
        task_root(&root, task_id).join("final.patch"),
        "diff --git a/file b/file\n",
    )
    .unwrap();
    let store = QueueStore::new(root.clone());
    let mut blocker = test_queue_item("sync");
    blocker.kind = QueueItemKind::RemoteSync {
        reason: "before previous apply".to_owned(),
        allow_dirty: false,
    };
    blocker.status = QueueItemStatus::Conflict;
    blocker.phase = QueuePhase::Rebase;
    blocker.error = Some("remote rebase conflicted".to_owned());
    store.write_item(&blocker).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    let should_quit = app
        .execute_confirmed(ConfirmAction::ApplyFinal { task_id }, &app_tx, &log_tx)
        .unwrap();

    assert!(!should_quit);
    assert!(
        app.queue_items
            .iter()
            .any(|item| matches!(item.kind, QueueItemKind::TaskDelivery { task_id: item_task_id, .. } if item_task_id == task_id))
    );
    assert!(app.queue_warning.as_deref().is_some_and(|warning| {
        warning.contains("Queue blocked") && warning.contains("remote rebase conflicted")
    }));
}

#[test]
fn failed_prompt_save_stops_late_completion_and_queue() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let id = app.active_pane_tab_id().unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.composer.set_prompt("initial".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Started {
            owner: None,
            persisted: tokio::sync::oneshot::channel().0,
            thread_id: "saved".into(),
            requested_service_tier: "standard".into(),
            effective_service_tier: None,
        },
    );
    app.composer.set_prompt("/compact".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    let tab = app.focused_chat().unwrap();
    assert_eq!(tab.queued_turns.len(), 1);
    let generation = tab.turn_generation;
    let turn_index = tab.active_turn_index.unwrap();
    let metadata = interactive_session_metadata_path(&root, tab.session_id);
    let fault = set_before_persist_fault_hook(move |path| {
        if path == metadata.as_std_path() {
            anyhow::bail!("submission write failed");
        }
        Ok(())
    });
    app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
    drop(fault);
    assert!(
        app.focused_chat()
            .unwrap()
            .cancellation_token
            .is_cancelled()
    );
    app.handle_codex_session_event_with_sender(
        id,
        generation,
        CodexSessionEvent::Finished {
            proposal: None,
            terminal: Box::new(InteractiveSessionTerminalResult::successful(
                codex_session_tab_ref(&app, id).session_id,
                turn_index,
                codex_session_tab_ref(&app, id).turn_generation,
                None,
                OffsetDateTime::now_utc(),
                StepUsageMetrics::default(),
                Vec::new(),
            )),
        },
        Some(&tx),
    );
    assert!(!app.focused_chat().unwrap().status.is_running());
    let records = load_interactive_sessions(&root).unwrap();
    assert_eq!(records[0].status, InteractiveSessionStatus::Killed);
    assert_eq!(records[0].last_replay().unwrap().prompt, "initial");
}

#[test]
fn workflow_agent_progress_dialog_opens_from_mouse_and_palette_and_scrolls() {
    use crate::agent_progress::{Context, Entry, Status, Update};
    use crate::harness_adapters::HarnessStreamEvent;
    let (_temp, root) = temp_root();
    let (mut app, tx, log) = test_app_with_channels(root.clone());
    let (key, id) = seed_detached_active_task(&mut app, &root, "implement");
    send_step_started(&mut app, key, id);
    let report = |app: &mut TuiApp, update| {
        app.handle_task_event(
            key,
            TaskEvent::Harness(HarnessStreamEvent::Progress {
                step_id: "step".into(),
                update,
            }),
        );
    };
    report(
        &mut app,
        Update::Context(Some(Context {
            used: 42000,
            capacity: Some(200000),
        })),
    );
    report(
        &mut app,
        Update::Checklist(
            (0..40)
                .map(|i| Entry {
                    status: match i {
                        0 => Status::Completed,
                        1 | 2 => Status::Active,
                        _ => Status::Pending,
                    },
                    text: format!("Item {i}"),
                })
                .collect(),
        ),
    );
    let tab_id = app.push_tab(MainTabKind::ActiveTask(
        super::super::tasks::active_task_tab(Some(key), "implement".into(), Some(id)),
    ));
    app.active_tasks.get_mut(&key).unwrap().tab_id = Some(tab_id);
    let buffer = render_to_buffer(&mut app, 120, 32);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Ctx 21%"), "{text}");
    assert!(text.contains("Checklist 1/40 · Item 1 +1"), "{text}");
    assert_eq!(app.layout.progress_hits.len(), 1);
    let (hit, owner) = app.layout.progress_hits[0];
    assert_eq!(owner, tab_id);
    assert!(
        app.palette_entries("progress")
            .iter()
            .any(|entry| entry.label == "Agent Progress")
    );
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    let text = render_to_text(&mut app, 130, 36);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("42,000 / 200,000 tokens"), "{text}");
    assert!(text.contains("Checklist   1/40"), "{text}");
    report(
        &mut app,
        Update::Context(Some(Context {
            used: 100000,
            capacity: Some(200000),
        })),
    );
    let text = render_to_text(&mut app, 130, 36);
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("100,000 / 200,000 tokens"), "{text}");
    assert!(text.contains("Checklist   1/40"), "{text}");
    // Arrow keys move one visual row and paging moves ten.
    for (code, expected) in [
        (KeyCode::Down, 1),
        (KeyCode::Down, 2),
        (KeyCode::Up, 1),
        (KeyCode::PageDown, 11),
        (KeyCode::PageUp, 1),
    ] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
        assert_eq!(app.progress_dialog, Some((tab_id, expected)), "{code:?}");
    }
    // Wheel events map onto the same one-row movement.
    app.handle_mouse_event(mouse(MouseEventKind::ScrollDown, 5, 5));
    assert_eq!(app.progress_dialog, Some((tab_id, 2)));
    app.handle_mouse_event(mouse(MouseEventKind::ScrollUp, 5, 5));
    assert_eq!(app.progress_dialog, Some((tab_id, 1)));
    // Releases and repeats never reach the dialog.
    for kind in [KeyEventKind::Release, KeyEventKind::Repeat] {
        let mut event = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        event.kind = kind;
        handle_terminal_event(&mut app, &tx, &log, Event::Key(event)).unwrap();
        assert_eq!(app.progress_dialog, Some((tab_id, 1)), "{kind:?}");
    }
    app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &tx,
        &log,
    )
    .unwrap();
    assert_eq!(app.progress_dialog, Some((tab_id, 10)));
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(render_to_text(&mut app, 130, 36).contains("Item 39"));
    app.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(render_to_text(&mut app, 66, 20).contains("Item 39"));
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(app.progress_dialog.is_none());
    let text = render_to_text(&mut app, 120, 32);
    assert!(!text.contains("Agent Progress"), "{text}");
    let entry = app
        .palette_entries("progress")
        .into_iter()
        .find(|entry| entry.label == "Agent Progress")
        .expect("workflow Agent Progress palette entry");
    app.execute_palette_entry(entry, &tx);
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    let text = render_to_text(&mut app, 130, 36);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("100,000 / 200,000 tokens"), "{text}");
    assert!(text.contains("Checklist   1/40"), "{text}");
    // Anchored rendering keeps separate scroll state beside the workflow dialog.
    let progress = app.active_tasks.get(&key).unwrap().progress.clone();
    let workflow_rows = app.progress_rows.clone();
    let (icons, palette) = (app.icon_mode, app.palette);
    let mut anchored_scroll = ProgressScroll::default();
    anchored_scroll.scroll_key(KeyCode::PageDown);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut anchored_rect = None;
    terminal
        .draw(|frame| {
            let area = frame.area();
            anchored_rect = progress.render_anchored_progress_dialog(
                frame,
                area,
                Rect::new(20, 2, 10, 1),
                icons,
                palette,
                &mut anchored_scroll,
            );
        })
        .unwrap();
    assert_eq!(anchored_rect, Some(Rect::new(15, 5, 20, 19)));
    assert_eq!(anchored_scroll.offset, 10);
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    assert_eq!(app.progress_rows, workflow_rows);
    app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert_eq!(app.progress_dialog, Some((tab_id, 1)));
    assert_eq!(anchored_scroll.offset, 10);
    assert!(render_to_text(&mut app, 130, 36).contains("Agent Progress"));
    assert_eq!(anchored_scroll.offset, 10);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    assert!(app.progress_dialog.is_none());
}

#[test]
fn workflow_agent_progress_dialog_sizes_to_longest_line() {
    use crate::agent_progress::{Context, Entry, Status, Update};
    use crate::harness_adapters::HarnessStreamEvent;
    use crate::tui::shared::{override_tui_running_status_frame, tui_running_status_icon};

    let (_temp, root) = temp_root();
    let (mut app, tx, _log) = test_app_with_channels(root.clone());
    let (key, id) = seed_detached_active_task(&mut app, &root, "implement");
    send_step_started(&mut app, key, id);
    let report = |app: &mut TuiApp, update| {
        app.handle_task_event(
            key,
            TaskEvent::Harness(HarnessStreamEvent::Progress {
                step_id: "step".into(),
                update,
            }),
        );
    };
    report(
        &mut app,
        Update::Context(Some(Context {
            used: 42000,
            capacity: Some(200000),
        })),
    );
    report(
        &mut app,
        Update::Checklist(vec![
            Entry {
                text: "done item".into(),
                status: Status::Completed,
            },
            Entry {
                text: "active item".into(),
                status: Status::Active,
            },
        ]),
    );
    let tab_id = app.push_tab(MainTabKind::ActiveTask(
        super::super::tasks::active_task_tab(Some(key), "implement".into(), Some(id)),
    ));
    app.active_tasks.get_mut(&key).unwrap().tab_id = Some(tab_id);
    let entry = app
        .palette_entries("progress")
        .into_iter()
        .find(|entry| entry.label == "Agent Progress")
        .expect("workflow Agent Progress palette entry");
    app.execute_palette_entry(entry, &tx);
    assert!(app.progress_dialog.is_some());

    let popup_width = |buffer: &Buffer| {
        let (title_x, y) = text_position(buffer, "Agent Progress").unwrap();
        let left = (0..title_x)
            .rev()
            .find(|x| buffer[(*x, y)].symbol() == "┌")
            .expect("popup left border");
        let right = (title_x..buffer.area.width)
            .find(|x| buffer[(*x, y)].symbol() == "┐")
            .expect("popup right border");
        right - left + 1
    };

    // Short content keeps the baseline width.
    let frame_guard = override_tui_running_status_frame(2);
    let buffer = render_to_buffer(&mut app, 200, 40);
    assert_eq!(popup_width(&buffer), 76);
    assert_eq!(popup_width(&render_to_buffer(&mut app, 160, 100)), 76);
    // The active marker is the shared animated running icon for this frame.
    let icon = tui_running_status_icon(app.icon_mode, 2);
    let text = buffer_to_text(&buffer);
    assert!(text.contains(&format!("{icon} active item")), "{text}");
    assert!(text.contains("✓ done item"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("42,000 / 200,000 tokens"), "{text}");

    // A 104-cell line grows the dialog to fit it exactly (plus borders).
    report(
        &mut app,
        Update::Checklist(vec![Entry {
            text: "x".repeat(100),
            status: Status::Pending,
        }]),
    );
    let buffer = render_to_buffer(&mut app, 200, 40);
    assert_eq!(popup_width(&buffer), 106);
    assert!(buffer_to_text(&buffer).contains(&"x".repeat(100)));

    // Unicode display widths count by cells, not characters.
    report(
        &mut app,
        Update::Checklist(vec![Entry {
            text: "界".repeat(40),
            status: Status::Completed,
        }]),
    );
    let buffer = render_to_buffer(&mut app, 200, 40);
    assert_eq!(popup_width(&buffer), 86);
    assert!(buffer_to_text(&buffer).contains("界"));

    // Growth stops at 90% of the terminal width; longer lines wrap.
    report(
        &mut app,
        Update::Checklist(vec![Entry {
            text: "y".repeat(300),
            status: Status::Pending,
        }]),
    );
    let buffer = render_to_buffer(&mut app, 200, 40);
    assert_eq!(popup_width(&buffer), 180);
    assert!(buffer_to_text(&buffer).contains(&"y".repeat(100)));
    drop(frame_guard);

    // On a small terminal the baseline width is preserved (full width).
    let buffer = render_to_buffer(&mut app, 60, 30);
    assert_eq!(popup_width(&buffer), 60);
}

#[test]
fn workflow_agent_progress_context_only_is_visible_but_not_openable_and_closes_dialog() {
    use crate::agent_progress::{Context, Entry, Status, Update};
    use crate::harness_adapters::HarnessStreamEvent;
    let (_temp, root) = temp_root();
    let (mut app, tx, _log) = test_app_with_channels(root.clone());
    let (key, id) = seed_detached_active_task(&mut app, &root, "implement");
    send_step_started(&mut app, key, id);
    let report = |app: &mut TuiApp, update| {
        app.handle_task_event(
            key,
            TaskEvent::Harness(HarnessStreamEvent::Progress {
                step_id: "step".into(),
                update,
            }),
        );
    };
    let palette_entry = |app: &TuiApp| {
        app.palette_entries("progress")
            .into_iter()
            .find(|entry| entry.label == "Agent Progress")
    };
    report(
        &mut app,
        Update::Context(Some(Context {
            used: 42000,
            capacity: Some(200000),
        })),
    );
    let tab_id = app.push_tab(MainTabKind::ActiveTask(
        super::super::tasks::active_task_tab(Some(key), "implement".into(), Some(id)),
    ));
    app.active_tasks.get_mut(&key).unwrap().tab_id = Some(tab_id);

    // Context alone stays visible but offers no hit or palette entry, and
    // clicking the reading does nothing.
    let buffer = render_to_buffer(&mut app, 120, 32);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Ctx 21%"), "{text}");
    assert!(app.layout.progress_hits.is_empty());
    assert!(palette_entry(&app).is_none());
    assert!(app.progress_dialog.is_none());
    let (x, y) = text_position(&buffer, "Ctx 21%").expect("context reading");
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(app.progress_dialog.is_none());

    // A notice by itself is dialog content and remains openable. A stale
    // hit or palette entry captured before the notice disappears must not
    // open (or keep) a dialog once only context remains.
    report(
        &mut app,
        Update::ProviderNotice(Some("Provider notice here".into())),
    );
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Provider notice here"), "{text}");
    assert_eq!(app.layout.progress_hits.len(), 1);
    assert_eq!(app.layout.progress_hits[0].1, tab_id);
    let stale_hit = app.layout.progress_hits[0].0;
    report(&mut app, Update::ProviderNotice(None));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        stale_hit.x,
        stale_hit.y,
    ));
    assert!(app.progress_dialog.is_none());

    report(
        &mut app,
        Update::ProviderNotice(Some("Provider notice here".into())),
    );
    let _ = render_to_buffer(&mut app, 120, 32);
    let stale_entry = palette_entry(&app).expect("notice-only palette entry");
    app.execute_palette_entry(stale_entry.clone(), &tx);
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    let text = render_to_text(&mut app, 130, 36);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(text.contains("Provider notice here"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    assert!(!text.contains("42,000"), "{text}");
    report(&mut app, Update::ProviderNotice(None));
    app.execute_palette_entry(stale_entry, &tx);
    assert!(app.progress_dialog.is_none());
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Ctx 21%"), "{text}");
    assert!(!text.contains("Agent Progress"), "{text}");
    assert!(app.layout.progress_hits.is_empty());
    assert!(palette_entry(&app).is_none());

    // Checklist content opens the dialog; clearing it closes the dialog.
    report(
        &mut app,
        Update::Checklist(vec![
            Entry {
                status: Status::Completed,
                text: "Done step".into(),
            },
            Entry {
                status: Status::Active,
                text: "Current step".into(),
            },
        ]),
    );
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Ctx 21%"), "{text}");
    assert!(text.contains("Checklist 1/2"), "{text}");
    assert_eq!(app.layout.progress_hits.len(), 1);
    let hit = app.layout.progress_hits[0].0;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    let text = render_to_text(&mut app, 130, 36);
    assert!(text.contains("Agent Progress"), "{text}");
    assert!(text.contains("Done step"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    report(&mut app, Update::Checklist(Vec::new()));
    let text = render_to_text(&mut app, 120, 32);
    assert!(app.progress_dialog.is_none());
    assert!(text.contains("Ctx 21%"), "{text}");
    assert!(!text.contains("Agent Progress"), "{text}");
    assert!(app.layout.progress_hits.is_empty());
    assert!(palette_entry(&app).is_none());

    // Tracked subagents likewise open the dialog; removing the last one
    // closes it when only context remains.
    app.active_tasks.get_mut(&key).unwrap().progress.apply(
        crate::agent_progress::acp_tool(
            "call",
            &serde_json::json!({
                "title": "launch_subagent",
                "rawInput": {"name": "Alpha", "role": "researcher"},
            }),
            false,
        )
        .unwrap(),
    );
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Ctx 21%"), "{text}");
    assert!(text.contains("Agents 1"), "{text}");
    assert_eq!(app.layout.progress_hits.len(), 1);
    let entry = palette_entry(&app).expect("subagent-only palette entry");
    app.execute_palette_entry(entry, &tx);
    assert_eq!(app.progress_dialog, Some((tab_id, 0)));
    let text = render_to_text(&mut app, 130, 36);
    assert!(text.contains("Subagents"), "{text}");
    assert!(text.contains("Alpha"), "{text}");
    assert!(!text.contains("Context window"), "{text}");
    app.active_tasks
        .get_mut(&key)
        .unwrap()
        .progress
        .agents
        .clear();
    let text = render_to_text(&mut app, 120, 32);
    assert!(app.progress_dialog.is_none());
    assert!(text.contains("Ctx 21%"), "{text}");
    assert!(!text.contains("Agent Progress"), "{text}");
    assert!(app.layout.progress_hits.is_empty());
    assert!(palette_entry(&app).is_none());
}

#[test]
fn markdown_result_fragment_scrolls_inside_dialog() {
    let (_temp, root) = temp_root();
    let answer = format!(
        "[jump](#details) [broken](#missing)\n\n{}## Details\n\nDone",
        "more\n\n".repeat(30)
    );
    let (id, task_dir) = write_completed_ask_task(&root, "ask", "Question", &answer);
    let mut app = test_app(root);
    let key = seed_active_task_for_finished_task(&mut app, id, task_dir.clone());
    finish_task_ok(&mut app, key, id, task_dir, TaskStatus::Completed);
    show_dashboard_for_modal(&mut app);
    let origin = app.active_tab_id();
    for label in ["broken", "jump"] {
        let buffer = render_to_buffer(&mut app, 100, 24);
        let (x, y) = text_position(&buffer, label).unwrap();
        let mut event = mouse(MouseEventKind::Down(MouseButton::Left), x, y);
        event.modifiers = KeyModifiers::CONTROL;
        app.handle_mouse_event(event);
        assert_eq!(app.active_tab_id(), origin);
        assert_eq!(app.error_message.take().is_some(), label == "broken");
    }
    assert!(render_to_text(&mut app, 100, 24).contains("Details"));
}
