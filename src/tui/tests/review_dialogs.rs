use super::*;

#[test]
fn dismissing_live_approval_with_esc_keeps_prompt_pending_without_idle() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.set_side_panel_visible(false);
    let (key, run) = running_step_task_for_idle_test(&mut app, &root, "approval timer");
    let task_id = run.metadata.id;
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_harness_question(
        &mut app,
        key,
        task_id,
        answer_tx,
        HarnessUserQuestion {
            explain: None,
            question: "Approve command execution?".to_owned(),
            options: vec![UserQuestionOption {
                label: "Approve".to_owned(),
                description: String::new(),
                recommended: true,
            }],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            restored_indices: Vec::new(),
        },
    );
    app.recent_tasks = vec![run];
    app.active_tasks.get_mut(&key).unwrap().last_activity_at =
        Some(OffsetDateTime::now_utc() - time::Duration::seconds(61));

    let text = render_to_text(&mut app, 120, 40);
    assert!(text.contains("Approve command execution?"), "{text}");
    assert!(!text.contains("idle "), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let text = render_to_text(&mut app, 120, 40);
    assert!(!text.contains("Approve command execution?"), "{text}");
    assert!(!text.contains("idle "), "{text}");
    assert!(
        app.active_tasks
            .get(&key)
            .unwrap()
            .pending_live_question
            .is_some()
    );
    assert!(answer_rx.try_recv().is_err());
}

#[test]
fn live_codex_approval_uses_first_line_as_title() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "codex approval");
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
                    question: "Approve Codex command execution?\nNeed network".to_owned(),
                    options: vec![UserQuestionOption {
                        label: "Approve".to_owned(),
                        description: "Allow the command.".to_owned(),
                        recommended: true,
                    }],
                    kind: HarnessQuestionKind::CodexAppServerApproval,
                    restored_indices: Vec::new(),
                }
                .into(),
            },
        ),
    }));
    show_dashboard_for_modal(&mut app);

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Approve Codex command execution?"), "{text}");
    assert!(text.contains("Need network"), "{text}");
    assert_eq!(
        text.matches("Approve Codex command execution?").count(),
        1,
        "{text}"
    );
}

#[test]
fn approval_dialog_below_first_row_right_card_keeps_buttons_inside() {
    for (step, presentation) in [
        (
            "plan",
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
        ),
        (
            "checkpoint",
            UserQuestionPresentation::Checkpoint {
                step: "checkpoint".to_owned(),
            },
        ),
    ] {
        let (_temp, root) = temp_root();
        let filler = (0..5)
            .map(|index| {
                dashboard_recent_task(&root, &format!("filler {index}"), TaskStatus::Completed)
            })
            .collect::<Vec<_>>();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "right side approval",
            step,
            "Continue?",
            presentation,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let mut app = test_app(root);
        app.recent_tasks = filler;
        app.recent_tasks.push(run.clone());
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let buffer = render_to_buffer(&mut app, 520, 32);
        let card = main_hit(
            &app,
            |kind| matches!(kind, MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id)) if *id == run.metadata.id),
        );
        let body = app.layout.approval_body_hit.as_ref().unwrap();

        assert!(
            body.dialog_area.y > card.area.y.saturating_add(card.area.height),
            "{step}"
        );
        assert_dashboard_connector_below(&buffer, card.area, "↑│");
        for button in &app.layout.approval_button_hits {
            assert!(point_in_rect(
                button.area.x,
                button.area.y,
                body.dialog_area
            ));
        }
    }
}

#[test]
fn checkpoint_approval_dialogs_hide_footer_prompts() {
    for (presentation, title, body_text, first_body_text, prompt) in [
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "Workflow Checkpoint",
            "checkpoint artifact",
            "{",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "Plan Checkpoint",
            "Generated plan",
            "Generated plan",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "! Review found blocking issues",
            "checkpoint artifact",
            "[x] [HIGH]    checkpoint artifact",
            "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        ),
        (
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            "Step Failure",
            "checkpoint failure",
            "Step: approval",
            "Step failed. Continue, retry, or stop the workflow.",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            prompt,
            presentation.clone(),
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let mut app = test_app(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let buffer = render_to_buffer(&mut app, 170, 30);
        let text = buffer_to_text(&buffer);

        assert!(text.contains(title));
        assert!(text.contains(body_text));
        assert_approval_body_starts_inside_margin(&buffer, &app);
        assert!(text.contains(first_body_text));
        assert!(text.contains("[ Continue ]"));
        if matches!(
            presentation,
            UserQuestionPresentation::ReviewApproval { .. }
        ) {
            assert!(text.contains("[ Rework ]"));
            assert!(text.contains("[ Block ]"));
        } else {
            assert!(text.contains("[ Retry ]"));
            assert!(text.contains("[ Stop ]"));
        }
        if matches!(presentation, UserQuestionPresentation::Failure { .. }) {
            assert!(text.contains(prompt));
        } else {
            assert!(!text.contains(prompt));
        }
    }
}

fn seed_conflict_scope(
    root: &Utf8Path,
    summary: &str,
    paths: &[&str],
    diff: &str,
) -> (uuid::Uuid, Utf8PathBuf, crate::artifacts::ConflictReview) {
    use crate::artifacts::{ConflictReview, ConflictReviewDecision};
    use sha2::{Digest, Sha256};

    let run = waiting_question_task_with_id(
        root,
        None,
        "checkpoint",
        "git",
        "Review extra changes",
        UserQuestionPresentation::ConflictScopeApproval { step: "git".into() },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::open(root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let parent = metadata.latest_step_execution("git").unwrap().sequence;
    let now = OffsetDateTime::now_utc();
    let execution = metadata.record_artifact_execution_start(
        "git_conflict_resolution",
        1,
        Some(HarnessRole::ConflictResolution),
        None,
        Vec::new(),
        now,
    );
    metadata.complete_step_execution(execution, now);
    store.replace_metadata(&metadata).unwrap();
    let path = store
        .execution(execution)
        .unwrap()
        .root()
        .join("conflict-scope.json");
    let hash = [0_u8; 32];
    write_json(
        &path,
        &json!({
            "task": metadata.id, "step": "git", "parent_execution": parent,
            "execution": execution, "phase": "git", "head": "abc",
            "original_sha256": hash, "resolution_sha256": hash, "conflicts": ["README.md"],
            "paths": paths, "summary": summary, "status": " M **literal**.txt",
            "diff": diff
        }),
    )
    .unwrap();
    let review = ConflictReview {
        execution,
        digest: Sha256::digest(fs::read(&path).unwrap()).into(),
        decision: ConflictReviewDecision::Pending,
        original_sha256: Some(hash),
        repair_execution: None,
    };
    metadata
        .step_mut("git")
        .unwrap()
        .retry_state
        .conflict_review = Some(review);
    store.replace_metadata(&metadata).unwrap();
    (metadata.id, path, review)
}

#[test]
fn conflict_scope_dialog_offers_explicit_approval_retry_and_stop() {
    let (_temp, root) = temp_root();
    let (id, path, review) =
        seed_conflict_scope(&root, "Resolved README", &["extra.txt"], "+extra text");
    let store = ArtifactStore::open(&root, id).unwrap();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    let text = render_to_text(&mut app, 110, 32);
    let displayed = app.layout.displayed_conflict_review.unwrap();
    assert_eq!(displayed.review, review);
    assert!(displayed.verified);
    for label in [
        "Review Extra Changes",
        "Extra changes (1)  line stats unavailable",
        "+extra text",
        "[ Approve ]",
        "[ Retry ]",
        "[ Stop ]",
    ] {
        assert!(text.contains(label), "{text}");
    }
    assert_eq!(text.matches("line stats unavailable").count(), 1);
    fs::write(path, "damaged").unwrap();
    // Painting keeps the last verified snapshot until a new projection arrives.
    let _ = render_to_text(&mut app, 110, 32);
    assert!(app.layout.displayed_conflict_review.unwrap().verified);
    app.handle_key(
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .step("git")
            .unwrap()
            .retry_state
            .conflict_review,
        Some(review)
    );
    app.refresh_tasks();
    let text = render_to_text(&mut app, 110, 32);
    assert!(!app.layout.displayed_conflict_review.unwrap().verified);
    assert!(
        text.contains("[ Retry ]") && !text.contains("[ Approve ]"),
        "{text}"
    );
    for key in [KeyCode::Char('r'), KeyCode::Esc] {
        app.handle_key(KeyEvent::new(key, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        assert_eq!(
            app.plan_approval_feedback.is_some(),
            key == KeyCode::Char('r')
        );
    }
    assert!(app.pending_user_question_dialog().is_none());
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
}

#[test]
fn conflict_scope_dialog_renders_markdown_and_literal_diff_without_io() {
    let (_temp, root) = temp_root();
    let summary = "## Repairs\n\n- **Updated** `module` and [link](#repairs)";
    let diff = "\
diff --git a/**name**.rs b/**name**.rs
--- a/**name**.rs
+++ b/**name**.rs
@@ -1,2 +1,3 @@
 context
-old
+**literal**
+addition
";
    let (id, ..) = seed_conflict_scope(&root, summary, &["**name**.rs", "unknown"], diff);
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    let _guard = crate::tui::guarded_fs::forbid_io();
    for palette in [ThemePalette::dark(), ThemePalette::light()] {
        app.palette = palette;
        let buffer = render_to_buffer(&mut app, 110, 42);
        let text = buffer_to_text(&buffer);
        let at = |s| text_position(&buffer, s).unwrap_or_else(|| panic!("missing {s} in {text}"));
        let headings = [
            "Summary",
            "Extra changes (2)  -0  +1  ~1  partial",
            "Original conflicts (1)",
            "Git status",
            "Full unified diff",
        ];
        assert!(headings.windows(2).all(|p| at(p[0]).1 < at(p[1]).1));
        for heading in headings {
            assert_eq!(buffer[at(heading)].fg, palette.accent);
            assert!(buffer[at(heading)].modifier.contains(Modifier::BOLD));
        }
        assert!(
            buffer[at("Updated module and link")]
                .modifier
                .contains(Modifier::BOLD)
        );
        assert!(!text.contains("## Repairs"));
        assert!(text.contains("line stats unavailable"));
        assert_eq!(buffer[at("**name**.rs")].fg, palette.accent);
        assert_eq!(buffer[at("README.md")].fg, palette.warning);
        assert_eq!(buffer[at("M **literal**.txt")].fg, palette.warning);
        assert_eq!(buffer[at("**literal**.txt")].fg, palette.text);
        for label in ["**name**.rs", "diff --git"] {
            assert!(buffer[at(label)].modifier.contains(Modifier::UNDERLINED));
        }
        assert!(
            !buffer[at("unknown")]
                .modifier
                .contains(Modifier::UNDERLINED)
        );
        assert_eq!(buffer[at("@@ -1")].fg, palette.warning);
        assert_eq!(buffer[at("--- a/")].fg, palette.accent);
        for (line, kind, side) in [
            ("-old", DiffRowKind::Deleted, DiffSide::Left),
            ("+**literal**", DiffRowKind::Added, DiffSide::Right),
        ] {
            let expected = diff_row_background(kind, side, palette).unwrap();
            assert_eq!(buffer[at(line)].bg, expected);
            assert_ne!(buffer[at(" context")].bg, expected);
        }
    }
    app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
    render_to_buffer(&mut app, 48, 24);
    let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        area.x,
        area.y,
    ));
    let copied = take_test_clipboard_text().unwrap();
    assert!(copied.contains(summary), "{copied}");
    assert!(copied.contains(diff.trim_end()), "{copied}");
}

fn click_conflict_row(app: &mut TuiApp, (x, y): (u16, u16)) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse_event(mouse(kind, x, y));
    }
}

#[test]
fn conflict_scope_dialog_navigates_wrapped_rows_preserves_drag_and_reflows_without_io() {
    let (_temp, root) = temp_root();
    let path = "components/first-directory/second-directory/third-directory/wrapped-file.rs";
    let diff = format!(
        "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,31 +1,32 @@\n-old\n+new\n+extra\n{}",
        (0..30)
            .map(|n| format!(" context {n}\n"))
            .collect::<String>()
    );
    let (id, ..) = seed_conflict_scope(
        &root,
        "## Resolved\n\nA long summary that wraps in the narrow view.",
        &[path],
        &diff,
    );
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    let _guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 54, 42);
    let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
    let (x, y) = text_position_in_area(&buffer, area, "wrapped-file.rs")
        .unwrap_or_else(|| panic!("{}", buffer_to_text(&buffer)));
    let counts = text_position_in_row(&buffer, "+1  ~1", y + 1)
        .unwrap_or_else(|| panic!("{}", buffer_to_text(&buffer)));
    assert!(counts.0 > area.x);
    assert!(text_position(&buffer, "components/").unwrap().1 < y);
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), x + 6, y));
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x + 6, y));
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .approval_body_scroll,
        0
    );
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Right), x, y));
    assert_eq!(take_test_clipboard_text().as_deref(), Some("wrapped"));

    click_conflict_row(&mut app, (x, y));
    for width in [54, 110, 54] {
        let buffer = render_to_buffer(&mut app, width, 42);
        let hit = app.layout.approval_body_hit.as_ref().unwrap();
        assert_eq!(
            text_position(&buffer, "diff --git").unwrap().1,
            hit.text_area.y
        );
    }
    let buffer = render_to_buffer(&mut app, 54, 42);
    let header = text_position(&buffer, "wrapped-file.rs").unwrap();
    assert!(header.1 > area.y);
    click_conflict_row(&mut app, header);
    let buffer = render_to_buffer(&mut app, 54, 42);
    assert_eq!(text_position(&buffer, "components/").unwrap().1, area.y);
    let file_y = text_position(&buffer, "wrapped-file.rs").unwrap().1;
    let counts = text_position_in_row(&buffer, "~1", file_y + 1).unwrap();
    click_conflict_row(&mut app, counts);
    let buffer = render_to_buffer(&mut app, 54, 42);
    assert_eq!(text_position(&buffer, "diff --git").unwrap().1, area.y);
    for key in [KeyCode::End, KeyCode::Home] {
        app.handle_key(KeyEvent::new(key, KeyModifiers::NONE), &tx, &logs)
            .unwrap();
        let text = render_to_text(&mut app, 54, 42);
        assert!(
            text.contains(if key == KeyCode::End {
                "context 29"
            } else {
                "Summary"
            }),
            "{text}"
        );
    }
}

#[test]
fn conflict_scope_dialog_rejects_stale_clicks_and_damaged_proposals() {
    use sha2::{Digest, Sha256};

    let (_temp, root) = temp_root();
    let patch = format!(
        "diff --git a/file b/file\n@@ -0,0 +1,30 @@\n{}",
        "+new\n".repeat(30)
    );
    let (id, path, mut review) = seed_conflict_scope(&root, "Important", &["file"], &patch);
    let store = ArtifactStore::open(&root, id).unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    let buffer = render_to_buffer(&mut app, 100, 24);
    let (x, y) = text_position(&buffer, "+30")
        .map(|(_, y)| {
            let row = y + 1;
            text_position_in_row(&buffer, "file", row).unwrap()
        })
        .unwrap();
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    assert!(app.mouse.file_press.is_some());
    let mut proposal: serde_json::Value = read_json(&path).unwrap();
    proposal["summary"] = json!("Different");
    write_json(&path, &proposal).unwrap();
    review.digest = Sha256::digest(fs::read(&path).unwrap()).into();
    let mut metadata = store.read_metadata().unwrap();
    metadata
        .step_mut("git")
        .unwrap()
        .retry_state
        .conflict_review = Some(review);
    store.replace_metadata(&metadata).unwrap();
    app.refresh_tasks();
    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("Different"), "{text}");
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, y));
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .approval_body_scroll,
        0
    );

    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
    fs::write(&path, "damaged").unwrap();
    app.refresh_tasks();
    app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x, y));
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .approval_body_scroll,
        0
    );
    let text = render_to_text(&mut app, 100, 24);
    assert!(
        text.contains("Unable to verify") && !text.contains("[ Approve ]"),
        "{text}"
    );
    assert!(
        app.layout
            .approval_body_hit
            .as_ref()
            .unwrap()
            .conflict_links
            .is_empty()
    );
    assert!(text.contains("[ Retry ]") && text.contains("[ Stop ]"));
}

#[test]
fn approval_dialog_button_focus_selects_continue_retry_and_stop() {
    let (_continue_temp, continue_root) = temp_root();
    let continue_metadata = seed_plan_approval_run(&continue_root, "## Plan\n- continue");
    let continue_store = ArtifactStore::find_from(&continue_root, continue_metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(continue_root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(continue_metadata.id));

    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let accepted = continue_store.read_metadata().unwrap();
    assert_eq!(accepted.status, TaskStatus::Queued);
    assert!(!continue_store.question_path("plan").exists());

    let (_retry_temp, retry_root) = temp_root();
    let retry_metadata = seed_plan_approval_run(&retry_root, "## Plan\n- retry");
    let (mut app, app_tx, log_tx) = test_app_with_channels(retry_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(retry_metadata.id));
    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Retry).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());

    let (_block_temp, block_root) = temp_root();
    let block_metadata = seed_plan_approval_run(&block_root, "## Plan\n- block");
    let block_store = ArtifactStore::find_from(&block_root, block_metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(block_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(block_metadata.id));
    render_to_buffer(&mut app, 100, 30);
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
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Block).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let blocked = block_store.read_metadata().unwrap();
    assert_eq!(blocked.status, TaskStatus::Blocked);
    assert!(!block_store.question_path("plan").exists());
}

#[test]
fn approval_dialog_stop_shortcut_is_immediate_and_uses_s_only() {
    for key in ['b', 'B', 'd', 'D'] {
        let (_temp, root) = temp_root();
        let metadata = seed_plan_approval_run(&root, "## Plan\n- keep waiting");
        let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

        app.handle_key(
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        let metadata = store.read_metadata().unwrap();
        assert_eq!(metadata.status, TaskStatus::WaitingForUser, "key {key}");
        assert_eq!(
            metadata.step("plan").unwrap().status,
            StepStatus::WaitingForUser,
            "key {key}"
        );
        assert!(store.question_path("plan").exists(), "key {key}");
        assert_ne!(
            app.status_message.as_deref(),
            Some(format!("task {} blocked", metadata.id).as_str()),
            "key {key}"
        );
    }

    for key in ['s', 'S'] {
        let (_temp, root) = temp_root();
        let metadata = seed_plan_approval_run(&root, "## Plan\n- stop waiting");
        let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

        app.handle_key(
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();

        let metadata = store.read_metadata().unwrap();
        assert_eq!(metadata.status, TaskStatus::Blocked, "key {key}");
        assert_eq!(
            metadata.step("plan").unwrap().status,
            StepStatus::Blocked,
            "key {key}"
        );
        assert!(!store.question_path("plan").exists(), "key {key}");
        assert_eq!(
            app.status_message.as_deref(),
            Some(format!("task {} blocked", metadata.id).as_str()),
            "key {key}"
        );
    }
}

#[test]
fn approval_dialog_normalizes_persisted_block_action_prompt_to_stop() {
    for (legacy_prompt, legacy_action, display_action) in [
        (
            "Step failed. Continue, retry, or block the workflow.",
            "block the workflow.",
            "stop the workflow.",
        ),
        (
            "Workflow tests failed. Continue to accept the failed tests artifact, retry/rework, or block the task.",
            "block the task.",
            "stop the task.",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            legacy_prompt,
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let mut app = test_app(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let buffer = render_to_buffer(&mut app, 100, 30);
        let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
        let text = buffer_area_text(&buffer, area)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        assert!(text.contains(display_action), "{text}");
        assert!(!text.contains(legacy_action), "{text}");
        let question_path = pending_question_path(&run, "approval");
        let question: serde_json::Value = read_json(question_path).unwrap();
        assert_eq!(question["question"], legacy_prompt);
    }
}

#[test]
fn review_effort_antigravity_implicit_baseline_and_execution_evidence() {
    use crate::task_runner::review_effort::ReviewEffortContext;
    let (_temp, root) = temp_root();
    let mut run = reworkable_review_blocked_task(&root);
    let meta = &mut run.metadata;
    let mut step = meta
        .graph
        .as_ref()
        .unwrap()
        .step("implement")
        .unwrap()
        .clone();
    step.harness = HarnessKind::FakeAntigravity;
    meta.runtime_options
        .get_or_insert_default()
        .review_rework_effort = crate::harness_config::ReviewReworkEffort::Adaptive;
    let mut audit = dashboard_harness_invocation_audit(
        "implement",
        1,
        HarnessInvocationStatus::Completed,
        "Gemini 4 Neon (Medium)",
        StepUsageMetrics::default(),
    );
    audit.harness = step.harness;
    audit.requested_model = None;
    audit.actual.as_mut().unwrap().effort = Some("Medium".into());
    let now = OffsetDateTime::UNIX_EPOCH;
    meta.record_step_execution_start("implement", 10, now);
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let context = |meta: &TaskMetadata| {
        ReviewEffortContext::new(
            meta,
            "review",
            &step,
            &Default::default(),
            &Default::default(),
        )
    };
    let review = serde_json::from_value(
        json!({"blockers":[{"impact":"high","issue":"A"},{"impact":"high","issue":"B"}]}),
    )
    .unwrap();
    audit.requested_model = Some("Gemini 4 Neon".into());
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let default = context(meta);
    assert!(default.levels.is_empty());
    assert_eq!(default.resolve(&review, &[0, 1], None).requested, None);
    audit.requested_model = None;
    audit.actual.as_mut().unwrap().model = Some("Gemini 4 Argon (Medium)".into());
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let mut draft = ReviewDraft {
        pending: None,
        choices: Default::default(),
        context: Some(context(meta)),
        checkpoint: crate::task_runner::ReviewCheckpoint::new(meta, "review", review.clone())
            .unwrap(),
        checked: vec![true, true],
        effort: None,
        picker: None,
        reviewed_by: None,
        cursor: 0,
        reveal_cursor: false,
        error: None,
    };
    assert_eq!(
        draft.recommendation().unwrap().model.as_deref(),
        Some("Gemini Argon")
    );
    let preview = super::super::model_execution::repair_preview(&draft).unwrap();
    assert_eq!(preview.provider, "Antigravity");
    assert_eq!(preview.model, "Neon");
    assert_eq!(preview.effort, "Auto · High");
    draft.effort = Some("Low".into());
    let preview = super::super::model_execution::repair_preview(&draft).unwrap();
    assert_eq!(preview.effort, "Low");
    assert_eq!(preview.auto_target, "High");
    assert!(
        preview
            .explanation
            .starts_with("You chose Low. Auto would use High")
    );
    audit.actual.as_mut().unwrap().model = Some("Gemini 4 Neon (Medium)".into());
    meta.step_executions.last_mut().unwrap().invocation = Some(Box::new((&audit).into()));
    let first = context(meta).resolve(&review, &[0, 1], None);
    assert_eq!(first.requested.as_deref(), Some("High"));
    meta.record_step_execution_start("implement", 11, now);
    let exec = meta.step_executions.last_mut().unwrap();
    exec.review_effort = Some(Box::new(first));
    exec.completed_at = Some(now);
    audit.requested_effort = Some("High".into());
    audit.actual = None;
    exec.invocation = Some(Box::new((&audit).into()));
    assert_eq!(
        super::super::tasks::review_effort_details(exec).unwrap(),
        "Adaptive · 2 High · Requested High · Unconfirmed"
    );
    exec.invocation.as_mut().unwrap().actual_effort = Some("Medium".into());
    assert!(
        super::super::tasks::review_effort_details(exec)
            .unwrap()
            .ends_with("Requested High · Confirmed Medium")
    );
    meta.record_step_execution_start("implement", 12, now);
    meta.step_executions.last_mut().unwrap().completed_at = Some(now);
    assert_eq!(
        context(meta)
            .resolve(&review, &[0], None)
            .requested
            .as_deref(),
        Some("XHigh")
    );
}

#[test]
fn review_effort_picker_cold_warm_and_dismissal() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers":[{"impact":"high","issue":"one"},{"impact":"high","issue":"two"}]}),
    );
    let (mut app, tx, log) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
    };
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let preview = render_to_text(&mut app, 110, 34);
        assert!(preview.contains("Rework with") && preview.contains("Effort [Auto"));
        assert!(!preview.contains("Planned") && !preview.contains("Unconfirmed"));
        press(&mut app, KeyCode::Char(' '));
        let changed = render_to_text(&mut app, 110, 34);
        assert!(changed.contains("1 of 2 selected"));
        assert!(!changed.contains("for 2 High findings"));
        press(&mut app, KeyCode::Char(' '));
        app.handle_key(ctrl_key('a'), &tx, &log).unwrap();
        render_to_text(&mut app, 110, 34);
        app.handle_key(ctrl_key('c'), &tx, &log).unwrap();
        let copied = take_test_clipboard_text().unwrap();
        assert!(copied.contains("one") && copied.contains("two"));
        assert!(!copied.contains("Rework with"));
        let draft = app
            .user_question_state
            .as_mut()
            .unwrap()
            .review
            .as_mut()
            .unwrap();
        draft.reviewed_by = Some("Codex / Astra 6.3 / High".into());
        let wide = render_to_text(&mut app, 120, 34);
        assert!(
            wide.lines()
                .any(|line| line.contains("selected ─") && line.contains("─ Codex / Astra")),
            "{wide}"
        );
        app.user_question_state
            .as_mut()
            .unwrap()
            .review
            .as_mut()
            .unwrap()
            .reviewed_by = Some("Codex".into());
        let buffer = render_to_buffer(&mut app, 120, 34);
        let pos = text_position(&buffer, "─ Reviewed by Codex").unwrap();
        assert_eq!(buffer[pos].fg, app.palette.border);
        let draft = app
            .user_question_state
            .as_mut()
            .unwrap()
            .review
            .as_mut()
            .unwrap();
        draft.reviewed_by = Some("界".repeat(100));
        let short = render_to_text(&mut app, 68, 14);
        assert!(short.contains("Rework with") && !short.contains("界界"));
        let hit = app.layout.approval_body_hit.as_ref().unwrap();
        assert_eq!(hit.viewport_height, 3);
        assert_eq!(hit.effort_button.unwrap().y, hit.body_area.bottom());
        assert!(!short.contains("Adaptive"));
        for width in 15..=17 {
            let tiny = render_to_text(&mut app, width, 34);
            assert!(
                tiny.contains("[P]") && tiny.contains("[M]") && tiny.contains("[F]"),
                "{tiny}"
            );
            assert!(!tiny.contains("Rework w"), "{tiny}");
        }
        press(&mut app, KeyCode::Char('P'));
        assert!(
            render_to_text(&mut app, 110, 34)
                .contains("Applies to future Implement work on this task")
        );
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert!(render_to_text(&mut app, 110, 34).contains("Neon"));
        press(&mut app, KeyCode::Char('M'));
        for c in "argon!".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert!(render_to_text(&mut app, 110, 34).contains("No matching models"));
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Enter);
        assert!(render_to_text(&mut app, 110, 34).contains("Argon"));
        press(&mut app, KeyCode::Char('f'));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('m'));
        for c in "gemini carbon".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert!(render_to_text(&mut app, 110, 34).contains("Effort [Low"));
        press(&mut app, KeyCode::Char('p'));
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        assert!(render_to_text(&mut app, 110, 34).contains("Effort [Auto"));
        press(&mut app, KeyCode::Char('f'));
        assert!(render_to_text(&mut app, 110, 34).contains("Rework effort"));
        press(&mut app, KeyCode::Esc);
        render_to_text(&mut app, 46, 19);
        let rect = app
            .layout
            .approval_body_hit
            .as_ref()
            .unwrap()
            .effort_button
            .unwrap();
        assert!(app.handle_review_checkbox_mouse_down(rect.x, rect.y));
        press(&mut app, KeyCode::Enter);
        assert!(
            app.user_question_state
                .as_ref()
                .unwrap()
                .review
                .as_ref()
                .unwrap()
                .picker
                .is_none()
        );
    }
}

#[test]
fn review_effort_model_refresh_tracks_filtered_highlight_without_io() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers":[{"impact":"high","issue":"first"}]}),
    );
    let (mut app, tx, log) = test_app_with_channels(root);
    let id = run.metadata.id;
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
    };
    let publish = |app: &mut TuiApp, models: &[&str], efforts: &[&str]| {
        let models = models
            .iter()
            .map(|value| json!({"value":value,"efforts":efforts}))
            .collect::<Vec<_>>();
        let catalog =
            serde_json::from_value(json!({"harnesses":{"codex":{"models":models}}})).unwrap();
        let preview = crate::task_runner::review_effort::preview(
            &run.metadata,
            "review",
            Default::default(),
            catalog,
        )
        .unwrap();
        app.dashboard_task_projections
            .get_mut(&id)
            .unwrap()
            .review_efforts
            .insert("review".into(), preview);
        render_to_text(app, 110, 34);
    };
    let _guard = super::super::guarded_fs::forbid_io();
    publish(&mut app, &["other", "test-a", "test-b"], &[]);
    press(&mut app, KeyCode::Char('m'));
    for c in "test".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Down);
    publish(&mut app, &["test-b", "other", "test-a", "test-c"], &[]);
    press(&mut app, KeyCode::Enter);
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    assert_eq!(draft.pending.as_ref().unwrap().model, "test-b");

    press(&mut app, KeyCode::Char('m'));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    publish(&mut app, &["test-b"], &["low", "high"]);
    press(&mut app, KeyCode::Enter);
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    assert!(draft.picker.is_none());
    assert_eq!(draft.pending.as_ref().unwrap().model, "test-b");

    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    publish(&mut app, &["test-b"], &["medium", "high", "low"]);
    press(&mut app, KeyCode::Enter);
    assert!(render_to_text(&mut app, 110, 34).contains("Effort [High"));
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Up);
    publish(&mut app, &["test-b"], &["high"]);
    press(&mut app, KeyCode::Enter);
    let draft = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap();
    assert_eq!(draft.picker.as_ref().unwrap().index, None);
    assert_eq!(draft.effort.as_deref(), Some("high"));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert!(render_to_text(&mut app, 110, 34).contains("Effort [Auto"));
}

#[test]
fn rated_review_checklist_wraps_scrolls_and_submits_original_indices() {
    let (_temp, root) = temp_root();
    let long = format!("First high {}\nsecond line", "wrapped issue ".repeat(35));
    let original = json!({"blockers": [
        {"impact": "low", "issue": "Low defect"},
        {"impact": "high", "issue": long},
        {"impact": "medium", "issue": "Medium defect"},
        {"impact": "high", "issue": "Second high"}
    ]});
    let run = seed_review_approval_run(&root, original.clone());
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.max_active_tasks = 0;
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    for mode in [IconMode::Nerd, IconMode::Unicode, IconMode::Ascii] {
        app.icon_mode = mode;
        let buffer = render_to_buffer(&mut app, 100, 32);
        let text = buffer_to_text(&buffer);
        let (x, y) = text_position(&buffer, " ─ 4 of 4 selected").unwrap();
        assert_eq!(
            buffer[(x + 1, y)].fg,
            app.palette.border_style().fg.unwrap()
        );
        assert_review_spacer(&app, &buffer);
        assert!(text.contains("[x] [HIGH]"));
        let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
        let continuation = text_position(&buffer, "second line").unwrap();
        assert_eq!(continuation.0, area.x + 14);
        assert!(continuation.1 > area.y + 1);
        for y in area.y..=continuation.1 {
            for x in area.x..area.right() {
                assert_eq!(buffer[(x, y)].bg, app.palette.review_focus.background);
            }
        }
        let second = text_position(&buffer, "Second high").unwrap().1;
        let medium = text_position(&buffer, "Medium defect")
            .unwrap_or_else(|| panic!("{text}"))
            .1;
        let low = text_position(&buffer, "Low defect")
            .unwrap_or_else(|| panic!("{text}"))
            .1;
        assert_eq!(second, continuation.1 + 2);
        assert_eq!(medium, second + 2);
        assert_eq!(low, medium + 2);
        assert_eq!(low + 1, area.bottom());
        for y in [second - 1, medium - 1, low - 1] {
            assert_review_gap(&buffer, area, y);
        }
        assert!(text.find("First high").unwrap() < text.find("Second high").unwrap());
        assert!(text.find("Second high").unwrap() < text.find("[MEDIUM]").unwrap());
        assert!(text.find("[MEDIUM]").unwrap() < text.find("[LOW]").unwrap());
        assert_button_focused(
            &buffer,
            &app,
            approval_button_hit(&app, ApprovalButton::Retry).area,
        );
    }
    press(&mut app, KeyCode::Char(' '));
    let text = render_to_text(&mut app, 68, 16);
    assert!(text.contains("3 of 4 selected"));
    assert!(text.contains("[ ] [HIGH]"));
    press(&mut app, KeyCode::PageDown);
    render_to_text(&mut app, 68, 16);
    assert!(approval_body_scroll(&app) > 0);
    press(&mut app, KeyCode::Down);
    let buffer = render_to_buffer(&mut app, 68, 16);
    assert_review_spacer(&app, &buffer);
    let position = text_position(&buffer, "Second high").unwrap();
    assert_eq!(buffer[position].bg, app.palette.review_focus.background);
    press(&mut app, KeyCode::Up);
    render_to_text(&mut app, 68, 16);
    assert_eq!(approval_body_scroll(&app), 0);
    press(&mut app, KeyCode::End);
    let buffer = render_to_buffer(&mut app, 68, 16);
    assert!(approval_body_scroll(&app) > 0);
    let row = text_position(&buffer, "Medium defect").unwrap().1;
    let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x;
    assert!(!app.handle_review_checkbox_mouse_down(x + 1, row - 1));
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), x + 1, row),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 32);
    assert!(text.contains("[ ] [MEDIUM]"));
    assert!(text.contains("2 of 4 selected"));
    take_test_clipboard_text();
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    let copy = take_test_clipboard_text().unwrap();
    assert_eq!(
        copy,
        format!(
            "[ ] [HIGH]    {long}\n\n[x] [HIGH]    Second high\n\n[ ] [MEDIUM]  Medium defect\n\n[x] [LOW]     Low defect"
        )
    );
    app.palette = ThemePalette::high_contrast();
    press(&mut app, KeyCode::Down);
    let buffer = render_to_buffer(&mut app, 100, 32);
    assert!(app.dialog_body_selection.is_none());
    assert_eq!(
        buffer[text_position(&buffer, "Low defect").unwrap()].bg,
        Color::LightYellow
    );
    press(&mut app, KeyCode::Up);
    let buffer = render_to_buffer(&mut app, 100, 32);
    let medium = &buffer[text_position(&buffer, "[MEDIUM]").unwrap()];
    assert_eq!(medium.bg, Color::LightYellow);
    assert_eq!(medium.fg, Color::Black);
    for key in ['w', 'W'] {
        press(&mut app, KeyCode::Char(key));
        assert!(app.plan_approval_feedback.is_none());
    }
    press(&mut app, KeyCode::Char('F'));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('r'));
    let buffer = render_to_buffer(&mut app, 100, 32);
    assert_review_spacer(&app, &buffer);
    let feedback = buffer_to_text(&buffer);
    assert!(feedback.contains("2 of 4 selected"));
    assert!(feedback.contains("Rework feedback (optional)"));
    assert!(!feedback.contains("Esc dismiss"));
    app.handle_user_question_paste("note");
    press(&mut app, KeyCode::Esc);
    assert!(app.plan_approval_feedback.is_none());
    assert!(app.pending_user_question_dialog().is_none());
    app.resume_task_or_reopen_user_input(run.metadata.id, &app_tx)
        .unwrap();
    assert!(render_to_text(&mut app, 100, 32).contains("2 of 4 selected"));
    let button = approval_button_hit(&app, ApprovalButton::Retry).area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), button.x, button.y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(render_to_text(&mut app, 100, 32).contains("note"));
    press(&mut app, KeyCode::Enter);
    let record = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.review, original);
    assert_eq!(record.selected_indices, Some(vec![3, 0]));
    assert_eq!(record.effort.unwrap().requested.as_deref(), Some("low"));
    assert_eq!(
        record.feedback,
        "[HIGH] Second high\n[LOW] Low defect\nnote"
    );
}

#[test]
fn review_checklist_focus_and_text_selection_use_independent_colors() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [
            {"impact":"high","issue":"First issue"},
            {"impact":"medium","issue":"Second issue"},
            {"impact":"low","issue":"Third issue"}
        ]}),
    );
    let dark = (
        Color::Rgb(48, 71, 102),
        Color::Rgb(244, 248, 255),
        [
            Color::Rgb(255, 180, 180),
            Color::Rgb(255, 224, 137),
            Color::Rgb(193, 221, 255),
        ],
    );
    let light = (
        Color::Rgb(207, 228, 255),
        Color::Rgb(17, 35, 57),
        [
            Color::Rgb(152, 33, 47),
            Color::Rgb(116, 67, 0),
            Color::Rgb(49, 76, 103),
        ],
    );
    let contrast = (Color::LightYellow, Color::Black, [Color::Black; 3]);
    for (palette, (bg, fg, labels)) in [
        (ThemePalette::default_theme(), dark),
        (ThemePalette::dark(), dark),
        (ThemePalette::light(), light),
        (ThemePalette::high_contrast(), contrast),
    ] {
        let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        app.palette = palette;
        app.palette.selection_fg = Color::Magenta;
        app.palette.selection_bg = Color::Green;
        for focused in 0..3 {
            let buffer = render_to_buffer(&mut app, 100, 30);
            let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
            assert_eq!(area.height, 5);
            for (i, normal) in [palette.error, palette.warning, palette.muted]
                .into_iter()
                .enumerate()
            {
                let y = area.y + i as u16 * 2;
                let label = &buffer[(area.x + 5, y)];
                if i == focused {
                    assert_eq!(label.fg, labels[i]);
                    for x in area.x..area.right() {
                        assert_eq!(buffer[(x, y)].bg, bg);
                    }
                    for x in [area.x, area.x + 14] {
                        assert_eq!(buffer[(x, y)].fg, fg);
                        assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
                    }
                } else {
                    assert_eq!(label.fg, normal);
                    assert_eq!(label.bg, Color::Reset);
                }
            }
            if focused < 2 {
                app.handle_key(
                    KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                    &app_tx,
                    &log_tx,
                )
                .unwrap();
            }
        }
        app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
        for (selection_fg, selection_bg) in
            [(Color::Magenta, Color::Green), (fg, bg), (labels[2], bg)]
        {
            app.palette.selection_fg = selection_fg;
            app.palette.selection_bg = selection_bg;
            let buffer = render_to_buffer(&mut app, 100, 30);
            let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
            let y = area.bottom() - 1;
            for (x, underlying) in [(area.x + 5, labels[2]), (area.x + 14, fg)] {
                let cell = &buffer[(x, y)];
                assert_eq!((cell.fg, cell.bg), (selection_fg, selection_bg));
                assert_eq!(
                    cell.modifier.contains(Modifier::UNDERLINED),
                    selection_fg == underlying && selection_bg == bg
                );
            }
            assert_eq!(buffer[(area.right() - 1, y)].bg, bg);
            assert_review_gap(&buffer, area, y - 1);
            assert!(
                !buffer[(area.x, area.y)]
                    .modifier
                    .contains(Modifier::UNDERLINED)
            );
        }
    }
}

#[test]
fn review_checklist_narrow_body_keeps_wide_characters_visible() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact":"high","issue":"中文描述\n第二行"}]}),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    for width in [18, 19, 20] {
        let buffer = render_to_buffer(&mut app, width, 30);
        let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
        assert_eq!(area.width, width - 4);
        let visible: String = (area.y..area.bottom())
            .map(|y| buffer_row_text(&buffer, y, area.x, area.width))
            .collect::<String>()
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert_eq!(visible, "[x][HIGH]中文描述第二行");
    }
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("[x] [HIGH]    中文描述\n第二行")
    );
}

#[test]
fn review_checklist_narrow_footer_keeps_buttons_on_their_hit_areas() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact":"high","issue":"plain issue"}]}),
    );
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.icon_mode = IconMode::Ascii;
    for width in [100, 40, 41, 54, 26] {
        let buffer = render_to_buffer(&mut app, width, 25);
        let text = buffer_to_text(&buffer);
        assert_review_spacer(&app, &buffer);
        assert_eq!(app.layout.approval_button_hits.len(), 3, "{text}");
        assert!(text.contains("1 of 1 selected"), "{text}");
        for hint in ["PgUp/PgDn", "Space Toggle", "Up/Down Navigate"] {
            assert!(!text.contains(hint), "{text}");
        }
        let area = app.layout.approval_body_hit.as_ref().unwrap().text_area;
        assert!(area.height >= 1);
        let first_button = approval_button_hit(&app, ApprovalButton::Continue).area.y;
        assert!(first_button > area.bottom());
        assert_review_gap(&buffer, area, first_button - 1);
        assert!(text.contains("Rework with"), "{text}");
        for (button, label) in [
            (ApprovalButton::Continue, "[ Continue ]"),
            (ApprovalButton::Retry, "[ Rework ]"),
            (ApprovalButton::Block, "[ Block ]"),
        ] {
            let area = approval_button_hit(&app, button).area;
            assert_eq!(
                text_position(&buffer, label),
                Some((area.x, area.y)),
                "{text}"
            );
            assert_eq!(area.width as usize, label.len());
            for x in area.x..area.right() {
                assert_eq!(
                    app.approval_button_hit_at(x, area.y).unwrap().button,
                    button
                );
            }
        }
    }
}

#[test]
fn review_checklist_wraps_opencode_trust_instructions() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact":"high","issue":"first"}]}),
    );
    let (mut app, tx, log) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 80, 24);
    for code in [
        KeyCode::Char('p'),
        KeyCode::Up, // Copilot
        KeyCode::Up, // Claude Code
        KeyCode::Up, // Muse
        KeyCode::Up, // OpenCode
        KeyCode::Enter,
        KeyCode::Enter,
    ] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
            .unwrap();
    }
    app.handle_user_question_paste("keep this note");
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx, &log)
        .unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 80, 24);
        assert!(text.contains("forgra trust opencode"), "{text}");
        assert!(
            text.contains("keep this note") && text.contains("first"),
            "{text}"
        );
        assert!(
            app.layout
                .approval_body_hit
                .as_ref()
                .unwrap()
                .viewport_height
                > 0
        );
    }
}

#[test]
fn review_checklist_lock_error_keeps_editor_and_selection_for_retry() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact":"high","issue":"first"}, {"impact":"high","issue":"second"}]}),
    );
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    render_to_text(&mut app, 100, 30);
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Enter);
    app.handle_user_question_paste("keep this note");
    press(&mut app, KeyCode::Left);
    let cursor = app.plan_approval_feedback.as_ref().unwrap().edit.cursor;
    render_to_text(&mut app, 100, 30);
    let hit = app.layout.approval_body_hit.as_ref().unwrap();
    let provider = hit.provider_button.unwrap();
    let model = hit.model_button.unwrap();
    assert!(app.handle_review_checkbox_mouse_down(provider.x, provider.y));
    render_to_text(&mut app, 100, 30);
    assert!(app.handle_review_checkbox_mouse_down(0, 0));
    assert!(app.handle_review_checkbox_mouse_down(model.x, model.y));
    render_to_text(&mut app, 100, 30);
    let row = app.layout.approval_body_hit.as_ref().unwrap().effort_rows[0].0;
    assert!(app.handle_review_checkbox_mouse_down(row.x, row.y));
    assert_eq!(
        app.plan_approval_feedback.as_ref().unwrap().edit.cursor,
        cursor
    );
    let pending = app
        .user_question_state
        .as_ref()
        .unwrap()
        .review
        .as_ref()
        .unwrap()
        .pending
        .clone()
        .unwrap();
    let lock = store.acquire_execution_lock().unwrap();
    press(&mut app, KeyCode::Enter);
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("Rework failed: task busy, try again"),
        "{text}"
    );
    assert!(text.contains("keep this note"));
    assert!(text.contains("1 of 2 selected"));
    assert!(store.latest_review_rework("implement").unwrap().is_none());
    drop(lock);
    press(&mut app, KeyCode::Enter);
    assert_eq!(
        store
            .read_metadata()
            .unwrap()
            .runtime_options
            .unwrap()
            .repair_models["implement"],
        pending
    );
    let record = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.selected_indices, Some(vec![1]));
    assert_eq!(record.effort.unwrap().requested.as_deref(), Some("low"));
    assert_eq!(record.feedback, "[HIGH] second\nkeep this note");
}

#[test]
fn review_checklist_rejects_and_discards_draft_from_earlier_blocked_execution() {
    let (_temp, root) = temp_root();
    let mut run = reworkable_review_blocked_task(&root);
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    run.metadata.step_mut("review").unwrap().pending_question = None;
    store.replace_metadata(&run.metadata).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.resume_selected_dashboard_task(&app_tx);
    assert_eq!(app.pending_modal_dialog_count(), 1);
    let press = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    };
    assert!(render_to_text(&mut app, 100, 30).contains("1 of 1 selected"));
    assert_eq!(app.pending_modal_dialog_count(), 1);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Enter);
    app.handle_user_question_paste("earlier note");

    let original = store.read_artifact("review").unwrap();
    run.metadata.step_mut("review").unwrap().record_attempt();
    store.replace_metadata(&run.metadata).unwrap();
    store
        .write_artifact("review", &original, &json!({"type": "object"}))
        .unwrap();
    run.metadata = store.read_metadata().unwrap();
    let review = run.metadata.step("review").unwrap();
    assert!(review.pending_question.is_none());
    press(&mut app, KeyCode::Enter);
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("review checkpoint changed"), "{text}");
    assert!(text.contains("earlier note"));
    assert!(store.latest_review_rework("implement").unwrap().is_none());
    app.stash_current_user_question_state();
    app.refresh_tasks();
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("1 of 1 selected"), "{text}");
    assert!(!text.contains("earlier note"));
    assert!(app.plan_approval_feedback.is_none());
    press(&mut app, KeyCode::Enter);
    assert!(!render_to_text(&mut app, 100, 30).contains("earlier note"));
}

#[test]
fn review_checklist_requires_a_selection_or_note() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact":"high","issue":"plain issue"}]}),
    );
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    assert!(render_to_text(&mut app, 100, 30).contains("[x] [HIGH]    plain issue"));
    for code in [KeyCode::Char(' '), KeyCode::Enter, KeyCode::Enter] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    }
    let text = render_to_text(&mut app, 100, 30);
    assert!(
        text.contains("Select a finding or enter feedback."),
        "{text}"
    );
    assert!(text.contains("0 of 1 selected"));
    assert!(store.latest_review_rework("implement").unwrap().is_none());
    let mut fresh = test_app(root);
    fresh.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    assert!(render_to_text(&mut fresh, 100, 30).contains("1 of 1 selected"));
    app.handle_user_question_paste("only the note");
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let record = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.selected_indices, Some(vec![]));
    assert_eq!(record.feedback, "only the note");
}

#[test]
fn blocking_review_approval_defaults_to_rework_and_enter_opens_feedback() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact":"high","issue":"README.md:1 describes the blocked behavior"}]}),
    );
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Retry).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let rework = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(
        rework.feedback,
        "[HIGH] README.md:1 describes the blocked behavior"
    );
    assert!(!rework.automatic);
    assert_eq!(rework.selected_indices, Some(vec![0]));

    let (_nav_temp, nav_root) = temp_root();
    let nav_run = seed_review_approval_run(
        &nav_root,
        json!({"blockers": [{"impact":"high","issue":"README.md:1 describes the wrong behavior"}]}),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(nav_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(nav_run.metadata.id));
    render_to_buffer(&mut app, 100, 30);
    app.handle_key(
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Block).area,
    );

    let key = UserQuestionKey::new(
        nav_run.metadata.id,
        nav_run.metadata.step("review").unwrap(),
        &UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
    );
    app.dismissed_user_questions.insert(key.clone());
    let entry = app
        .palette_entries("Review checkpoint")
        .into_iter()
        .find(|entry| {
            matches!(&entry.kind, PaletteEntryKind::PlanApproval { key: entry_key } if entry_key == &key)
        })
        .expect("review checkpoint palette entry");
    app.execute_palette_entry(entry, &app_tx);
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Retry).area,
    );
}

#[test]
fn blocking_review_continue_activations_persist_warning_without_confirmation() {
    for activation in ["mouse", "enter", "c", "a"] {
        let (_temp, root) = temp_root();
        let run = seed_review_approval_run(
            &root,
            json!({"blockers": [{"impact":"high","issue":"Authentication can be bypassed"}, {"impact":"high","issue":"An expired session stays active"}]}),
        );
        let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.max_active_tasks = 0;
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        let buffer = render_to_buffer(&mut app, 110, 34);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("[ Continue ]"), "{activation}: {text}");
        for blocker in [
            "Authentication can be bypassed",
            "An expired session stays active",
        ] {
            assert_eq!(text.matches(blocker).count(), 1, "{text}");
        }
        assert!(!text.contains("Filter:"), "{text}");
        assert!(
            !text.contains("Override & Continue"),
            "{activation}: {text}"
        );
        app.handle_key(
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        assert!(render_to_text(&mut app, 110, 34).contains("1 of 2 selected"));
        match activation {
            "mouse" => {
                let hit = approval_button_hit(&app, ApprovalButton::Continue);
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
            }
            "enter" => {
                app.handle_key(
                    KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
                    &app_tx,
                    &log_tx,
                )
                .unwrap();
                app.handle_key(
                    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    &app_tx,
                    &log_tx,
                )
                .unwrap();
            }
            "c" | "a" => {
                let shortcut = activation.chars().next().unwrap();
                app.handle_key(
                    KeyEvent::new(KeyCode::Char(shortcut), KeyModifiers::NONE),
                    &app_tx,
                    &log_tx,
                )
                .unwrap();
            }
            _ => unreachable!(),
        }

        assert!(app.confirmation.is_none(), "{activation}");
        assert!(!store.question_path("review").exists(), "{activation}");
        let metadata = store.read_metadata().unwrap();
        assert_eq!(metadata.status, TaskStatus::Queued, "{activation}");
        assert!(
            metadata
                .step("review")
                .unwrap()
                .warnings
                .iter()
                .any(|warning| {
                    warning.contains("blocking review override accepted")
                        && warning.contains("Authentication can be bypassed")
                }),
            "{activation}"
        );
    }
}

#[test]
fn blocking_review_continue_fails_closed_when_blocker_is_blank() {
    let (_temp, root) = temp_root();
    let run =
        seed_review_approval_run(&root, json!({"blockers": [{"impact":"high","issue":"  "}]}));
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Review artifact could not be parsed."));
    app.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|error| error.contains("review blocker must be non-empty"))
    );
    assert!(app.confirmation.is_none());
    assert!(store.question_path("review").exists());
    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::WaitingForUser);
    assert!(metadata.step("review").unwrap().warnings.is_empty());
}

#[test]
fn review_minimum_optional_checklist_keeps_continue_focus() {
    let (_temp, root) = temp_root();
    let mut run = seed_review_approval_run(
        &root,
        json!({"blockers":[{"impact":"low","issue":"optional"}]}),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    run.metadata.runtime_options = Some(TaskOptions::default());
    store.replace_metadata(&run.metadata).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let _guard = super::super::guarded_fs::forbid_io();
    for count in [0, 1] {
        let buffer = render_to_buffer(&mut app, 120, 32);
        assert_button_focused(
            &buffer,
            &app,
            approval_button_hit(&app, ApprovalButton::Continue).area,
        );
        let text = render_to_text(&mut app, 120, 32);
        assert_review_spacer(&app, &buffer);
        assert!(text.contains("Review passed · Minimum Medium"), "{text}");
        assert!(text.contains(&format!("{count} of 1 selected")));
        if count == 1 {
            break;
        }
        app.handle_key(
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    drop(_guard);
    app.max_active_tasks = 0;
    for code in [KeyCode::Char('r'), KeyCode::Enter] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &app_tx, &log_tx)
            .unwrap();
    }
    let record = store.latest_review_rework("implement").unwrap().unwrap();
    assert_eq!(record.feedback, "[LOW] optional");
    assert_eq!(record.selected_indices, Some(vec![0]));
}

#[test]
fn empty_review_retry_requires_feedback_and_checks_freshness() {
    for stale in [false, true] {
        let (_temp, root) = temp_root();
        let run = seed_review_approval_run(&root, json!({"blockers": []}));
        let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
        let original = store.read_artifact("implement").unwrap();
        let (mut app, tx, log) = test_app_with_channels(root);
        app.max_active_tasks = 0;
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        assert!(
            app.dashboard_task_projections[&run.metadata.id]
                .review_efforts
                .is_empty()
        );
        let press = |app: &mut TuiApp, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &log)
                .unwrap();
        };
        {
            let _guard = super::super::guarded_fs::forbid_io();
            for key in ['f', 'F'] {
                let text = render_to_text(&mut app, 110, 32);
                assert!(text.contains("No findings.") && text.contains("[ Retry ]"));
                assert!(text.contains("[ Stop ]") && !text.contains("Rework"));
                let hit = app.layout.approval_body_hit.as_ref().unwrap();
                assert!(hit.effort_button.is_none());
                assert_eq!(hit.wrapped_row_count, 1);
                press(&mut app, KeyCode::Char(key));
                assert!(
                    app.user_question_state
                        .as_ref()
                        .unwrap()
                        .review
                        .as_ref()
                        .unwrap()
                        .picker
                        .is_none()
                );
            }
        }
        if stale {
            press(&mut app, KeyCode::Right);
            press(&mut app, KeyCode::Enter);
        } else {
            press(&mut app, KeyCode::Char('R'));
        }
        app.handle_user_question_paste("  ");
        press(&mut app, KeyCode::Enter);
        assert!(render_to_text(&mut app, 110, 32).contains("Enter feedback to retry Review."));
        app.handle_user_question_paste("check again");
        if stale {
            let mut metadata = store.read_metadata().unwrap();
            metadata.step_mut("review").unwrap().attempts += 1;
            store.replace_metadata(&metadata).unwrap();
        }
        press(&mut app, KeyCode::Enter);
        let note = store.latest_step_retry_feedback("review").unwrap();
        if stale {
            assert!(note.is_none());
            assert!(
                app.error_message
                    .as_deref()
                    .unwrap()
                    .contains("checkpoint changed")
            );
            assert_eq!(
                app.plan_approval_feedback
                    .as_ref()
                    .unwrap()
                    .edit
                    .trimmed_text(),
                "check again"
            );
        } else {
            assert_eq!(note.unwrap().feedback, "check again");
            assert!(!store.question_path("review").exists());
            assert!(app.plan_approval_feedback.is_none());
            assert_eq!(store.read_metadata().unwrap().status, TaskStatus::Queued);
        }
        assert_eq!(
            store
                .read_metadata()
                .unwrap()
                .step("implement")
                .unwrap()
                .status,
            StepStatus::Completed
        );
        assert_eq!(store.read_artifact("implement").unwrap(), original);
        assert!(store.latest_review_rework("implement").unwrap().is_none());
    }
}

#[test]
fn passing_review_approval_defaults_continue_and_enter_continues() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(&root, json!({"blockers": []}));
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 26, 20);
            assert!(text.contains("Passed · Minimum Low"), "{text}");
        }
    }
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let metadata = store.read_metadata().unwrap();
    assert_eq!(metadata.status, TaskStatus::Queued);
    assert!(!store.question_path("review").exists());
    assert!(app.plan_approval_feedback.is_none());
    assert!(metadata.step("review").unwrap().warnings.is_empty());
}

#[test]
fn malformed_review_approval_continue_fails_closed() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact":"high","issue":"README.md:1 describes the wrong behavior"}]}),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let question = store.question_path("review");
    let path = step_artifact_path(&run, "review");
    fs::write(&path, "{ malformed review").unwrap();
    let before = fs::read(run.task_dir.join("task.json")).unwrap();
    assert!(ArtifactStore::find_from(&root, run.metadata.id).is_err());
    let (app, _, _) = test_app_with_channels(root);
    assert!(
        !app.recent_tasks
            .iter()
            .any(|task| task.metadata.id == run.metadata.id)
    );
    assert!(question.exists());
    assert_eq!(fs::read(run.task_dir.join("task.json")).unwrap(), before);
    assert_eq!(fs::read_to_string(path).unwrap(), "{ malformed review");
}

#[test]
fn non_review_approval_dialogs_default_continue() {
    let (_plan_temp, plan_root) = temp_root();
    let plan_metadata = seed_plan_approval_run(&plan_root, "## Plan\n- keep default");
    let mut app = test_app(plan_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(plan_metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );

    let (_checkpoint_temp, checkpoint_root) = temp_root();
    let checkpoint_run = waiting_question_task_with_id(
        &checkpoint_root,
        None,
        "checkpoint",
        "gate",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "gate".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let mut app = test_app(checkpoint_root);
    app.selected_task_card = Some(TaskCardSelection::Recent(checkpoint_run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);
    assert_button_focused(
        &buffer,
        &app,
        approval_button_hit(&app, ApprovalButton::Continue).area,
    );
}

#[test]
fn checkpoint_approval_retry_feedback_renders_input_row_for_all_presentations() {
    for (presentation, title, prompt) in [
        (
            UserQuestionPresentation::Checkpoint {
                step: "gate".to_owned(),
            },
            "Workflow Checkpoint",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::PlanApproval {
                plan_step: "plan".to_owned(),
            },
            "Plan Checkpoint",
            "Step completed. Continue, retry, or stop the workflow.",
        ),
        (
            UserQuestionPresentation::ReviewApproval {
                review_step: "review".to_owned(),
            },
            "! Review found blocking issues",
            "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        ),
        (
            UserQuestionPresentation::Failure {
                step: "approval".to_owned(),
            },
            "Step Failure",
            "Step failed. Continue, retry, or stop the workflow.",
        ),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "approval",
            prompt,
            presentation,
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let (mut app, app_tx, log_tx) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

        render_to_buffer(&mut app, 170, 30);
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
        let buffer = render_to_buffer(&mut app, 170, 30);
        let text = buffer_to_text(&buffer);

        assert!(text.contains(title));
        assert!(text.contains("> "));
        let prefix = text_position(&buffer, "> ").expect("feedback input prefix");
        let input_x = prefix.0.saturating_sub(1);
        let label = text_position(&buffer, "Reject feedback")
            .or_else(|| text_position(&buffer, "Rework feedback"))
            .expect("feedback label");
        assert_eq!(prefix.1, label.1.saturating_add(2));
        assert_eq!(buffer[prefix].bg, app.palette.composer_bg);
        assert_eq!(
            buffer[(prefix.0.saturating_add(6), prefix.1)].bg,
            app.palette.composer_bg
        );
        let body = app.layout.approval_body_hit.as_ref().unwrap();
        assert_dialog_text_box_bg(
            &buffer,
            input_x,
            prefix.1.saturating_sub(1),
            body.dialog_area.width.saturating_sub(4),
            app.palette.composer_bg,
        );
        assert_blank_row_above_reject_feedback(&buffer, label, body.dialog_area);
        let title_position = text_position(&buffer, title).expect("approval dialog title");
        assert_approval_dialog_bottom_border_follows_margin(
            &buffer,
            title_position,
            prefix.1.saturating_add(1),
        );
    }
}

#[test]
fn approval_feedback_cursor_inserts_at_moved_position_and_sets_backend_caret() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- cursor test");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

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
    for ch in "abcd".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_key(
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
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
    app.handle_key(
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let feedback = app.plan_approval_feedback.as_ref().unwrap();
    assert_eq!(feedback.edit.text, "abcXd");
    assert_eq!(feedback.edit.cursor, "abcX".len());
    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 30);
    let input = text_position(&buffer, "> abcXd").expect("feedback input");
    let label = text_position(&buffer, "Reject feedback").expect("feedback label");
    assert_eq!(input.1, label.1.saturating_add(2));
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (
            input
                .0
                .saturating_sub(1)
                .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16)
                .saturating_add("abcX".len() as u16),
            input.1
        )
    );
}

#[test]
fn approval_feedback_two_rows_use_top_rows_with_aligned_continuation() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- multiline layout");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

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
    let feedback = app.plan_approval_feedback.as_mut().unwrap();
    feedback.edit.text = "alpha beta\ngamma delta".to_owned();
    feedback.edit.cursor = feedback.edit.text.len();
    feedback.edit.caret_epoch = Instant::now();

    let buffer = render_to_buffer(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    let lines = text.lines().collect::<Vec<_>>();
    let label = text_position(&buffer, "Reject feedback").expect("feedback label");
    let first = text_position(&buffer, "alpha beta").expect("first feedback row");
    let second = text_position(&buffer, "gamma delta").expect("second feedback row");

    assert_eq!(first.1, label.1.saturating_add(1));
    assert_eq!(second.1, label.1.saturating_add(2));
    assert_eq!(first.0, second.0);
    assert!(lines[first.1 as usize].contains("> alpha beta"));
    assert!(!lines[second.1 as usize].contains("> gamma delta"));
}

#[test]
fn approval_feedback_does_not_reset_replaced_checkpoint() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- multiline feedback");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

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
    app.handle_key(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
    store
        .write_markdown_artifact("plan", "## Replacement plan")
        .unwrap();
    app.refresh_tasks();
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        store.read_metadata().unwrap().status,
        TaskStatus::WaitingForUser
    );
    assert!(app.active_tasks.is_empty());
    assert!(app.plan_approval_feedback.is_none());
}

#[test]
fn approval_feedback_shift_enter_submits_multiline_feedback() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- multiline feedback");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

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
    for ch in "first".chars() {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
    }
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "second".chars() {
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

    let store = ArtifactStore::find_from(&root, metadata.id).unwrap();
    let revision = store.latest_plan_revision("plan").unwrap().unwrap();
    assert_eq!(revision.feedback, "first\nsecond");
}

#[test]
fn approval_feedback_overflow_scrolls_three_row_viewport_with_caret() {
    let (_temp, root) = temp_root();
    let metadata = seed_plan_approval_run(&root, "## Plan\n- overflow feedback");
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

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
    let feedback = app.plan_approval_feedback.as_mut().unwrap();
    feedback.edit.text = "line01\nline02\nline03\nline04\nline05".to_owned();
    feedback.edit.cursor = feedback.edit.text.len();
    feedback.edit.caret_epoch = Instant::now();

    let (buffer, cursor_visible, cursor_position) = render_to_backend_state(&mut app, 100, 30);
    let text = buffer_to_text(&buffer);
    assert!(!text.contains("line01"));
    assert!(!text.contains("line02"));
    assert!(text.contains("line03"));
    assert!(text.contains("line04"));
    assert!(text.contains("line05"));
    let line05 = text_position(&buffer, "line05").expect("visible final feedback line");
    assert!(cursor_visible);
    assert_eq!(
        cursor_position,
        (line05.0.saturating_add("line05".len() as u16), line05.1)
    );
}

#[test]
fn short_approval_dialog_height_fits_content() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(step_artifact_path(&run, "plan"), "Approve it").unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 30);

    let title = text_position(&buffer, "Plan Checkpoint").unwrap();
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    assert_approval_dialog_bottom_border_follows_margin(&buffer, title, continue_hit.area.y);
}

#[test]
fn long_approval_dialog_grows_to_ninety_percent() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let long_plan = (1..=200)
        .map(|line| format!("- plan body line {line:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(step_artifact_path(&run, "plan"), long_plan).unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let buffer = render_to_buffer(&mut app, 100, 40);

    let title = text_position(&buffer, "Plan Checkpoint").unwrap();
    let continue_hit = approval_button_hit(&app, ApprovalButton::Continue);
    assert_eq!(
        app.layout
            .approval_body_hit
            .as_ref()
            .unwrap()
            .dialog_area
            .height,
        36,
        "expanded popup should reach 90 percent"
    );
    assert_eq!(
        continue_hit.area.y.saturating_sub(title.1),
        33,
        "button row should leave the bottom margin inside the expanded dialog"
    );
}

#[test]
fn hidden_plan_approval_dialog_preserves_scroll_when_reopened() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(80)).unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 18);
    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 100, 18);
    let scrolled = approval_body_scroll(&app);
    assert!(scrolled > 0);

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 18);
    assert!(!text.contains("Plan Checkpoint"));

    let entry = app
        .palette_entries("Plan checkpoint")
        .into_iter()
        .find(|entry| matches!(entry.kind, PaletteEntryKind::PlanApproval { .. }))
        .expect("plan checkpoint palette entry");
    app.execute_palette_entry(entry, &app_tx);
    render_to_text(&mut app, 100, 18);
    assert_eq!(approval_body_scroll(&app), scrolled);
}

#[test]
fn review_approval_dialog_right_click_copies_displayed_findings() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [
            {"impact": "high", "issue": "First finding"},
            {"impact": "medium", "issue": "Second finding"}
        ]}),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 30);
    let hit = app.layout.approval_body_hit.clone().expect("review body");
    let body = hit.text_area;
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    let selection_before = app.dialog_body_selection.clone();
    take_test_clipboard_text();
    let checkbox_row = hit
        .review_checkbox_rows
        .first()
        .copied()
        .expect("review checkbox row")
        .saturating_sub(hit.scroll) as u16
        + hit.text_area.y;
    for column in [body.x, body.x + 1, body.x + 2] {
        app.status_message = None;
        app.error_message = None;
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Right),
            column,
            checkbox_row,
        ));
        assert!(take_test_clipboard_text().is_none());
        assert_eq!(app.status_message, None);
        assert_eq!(app.error_message, None);
        assert_eq!(app.dialog_body_selection, selection_before);
    }
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        body.x + 4,
        body.y,
    ));
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("[x] [HIGH]    First finding\n\n[x] [MEDIUM]  Second finding")
    );
    assert_eq!(app.status_message.as_deref(), Some("copied dialog text"));
    assert_eq!(app.error_message, None);
    assert_eq!(app.dialog_body_selection, selection_before);
}

#[test]
fn review_approval_dialog_right_click_ignores_open_effort_picker_overlap() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({"blockers": [{"impact": "high", "issue": "First finding"}]}),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 110, 34);
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    let selection_before = app.dialog_body_selection.clone();
    app.handle_key(
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 110, 34);
    let hit = app.layout.approval_body_hit.clone().expect("review body");
    assert!(
        !hit.effort_rows.is_empty(),
        "effort picker rows are rendered beside its button"
    );
    // The anchored picker may no longer cover the findings, but a
    // right-click on the body is still ignored while it is open.
    let (picker_x, picker_y) = (hit.text_area.x + 4, hit.text_area.y);
    take_test_clipboard_text();
    app.status_message = None;
    app.error_message = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        picker_x,
        picker_y,
    ));
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.status_message, None);
    assert_eq!(app.error_message, None);
    assert_eq!(app.dialog_body_selection, selection_before);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .review
            .as_ref()
            .unwrap()
            .picker
            .is_some()
    );

    app.handle_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 110, 34);
    app.status_message = None;
    app.error_message = None;
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Right),
        hit.text_area.x + 4,
        hit.text_area.y,
    ));
    assert_eq!(
        take_test_clipboard_text().as_deref(),
        Some("[x] [HIGH]    First finding")
    );
    assert_eq!(app.status_message.as_deref(), Some("copied dialog text"));
    assert_eq!(app.dialog_body_selection, selection_before);
}

#[test]
fn structured_review_dialog_copies_displayed_blockers() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "review",
        "approval",
        "Review blocked the workflow. Continue, retry/rework, or stop the task.",
        UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    render_to_text(&mut app, 100, 24);

    take_test_clipboard_text();
    app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
    app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
    let copied = take_test_clipboard_text().expect("copied dialog text");
    assert_eq!(copied, "[x] [HIGH]    checkpoint artifact");
}

#[test]
fn generic_checkpoint_approval_uses_scrollable_renderer() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "approval",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "gate".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let values = (1..=80)
        .map(|line| format!("checkpoint body line {line:03}"))
        .collect::<Vec<_>>();
    fs::write(
        step_artifact_path(&run, "gate"),
        serde_json::to_string_pretty(&serde_json::json!({ "lines": values })).unwrap(),
    )
    .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 18);
    assert!(text.contains("Workflow Checkpoint"));
    assert!(text.contains("checkpoint body line 001"));

    app.handle_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_text(&mut app, 100, 18);
    assert!(approval_body_scroll(&app) > 0);
}

#[test]
fn generic_checkpoint_approval_loads_markdown_artifact_from_step_metadata() {
    let (_temp, root) = temp_root();
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "ask",
        "ask",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "ask".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    store
        .write_markdown_artifact(
            "ask",
            "## Answer\n\nManual ask checkpoint answer.\n\n- [x] Done",
        )
        .unwrap();
    run.metadata = store.read_metadata().unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 24);

    assert!(text.contains("Manual ask checkpoint answer."), "{text}");
    app.icon_mode = IconMode::Ascii;
    assert!(render_to_text(&mut app, 100, 24).contains("[x] Done"));
    assert!(
        !text.contains("Checkpoint artifact could not be loaded."),
        "{text}"
    );
}

#[test]
fn implementation_checkpoint_markdown_live_approval_fallbacks_copy_and_resize_without_io() {
    for (summary, validation, expect_summary, expect_validation) in [
        (
            " \n\t",
            "```\nunclosed fence\n```",
            "No summary reported.",
            "unclosed fence",
        ),
        (
            "## Outcome\n\n- **bold** item and `code`\n\n[jump](#details)\n\n## Details\n\nMore",
            " ",
            "Outcome",
            "No validation summary reported.",
        ),
    ] {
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
                "summary": summary,
                "validation_summary": validation,
                "changed_files": ["src/lib.rs"],
                "file_line_stats": null,
                "patch_artifact": null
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

        let (mut app, tx, logs) = test_app_with_channels(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        let _guard = crate::tui::guarded_fs::forbid_io();
        for width in [100u16, 44, 100] {
            let text = render_to_text(&mut app, width, 30);
            assert!(text.contains("Implementation Result"), "{text}");
            assert!(text.contains("Summary"), "{text}");
            assert!(!text.contains("```"), "{text}");
            if width == 100 {
                assert!(text.contains("Validation summary"), "{text}");
                assert!(text.contains(expect_summary), "{text}");
                assert!(text.contains(expect_validation), "{text}");
                assert!(text.contains("Changed files (1)"), "{text}");
                assert!(text.contains("- src/lib.rs"), "{text}");
            }
        }
        app.handle_key(ctrl_key('a'), &tx, &logs).unwrap();
        app.handle_key(ctrl_key('c'), &tx, &logs).unwrap();
        let copied = take_test_clipboard_text().unwrap();
        assert!(copied.contains(expect_summary), "{copied}");
        assert!(copied.contains(expect_validation), "{copied}");
        if summary.trim().is_empty() {
            assert!(copied.contains("No summary reported."), "{copied}");
            assert!(copied.contains(validation), "{copied}");
        } else {
            assert!(copied.contains(summary), "{copied}");
            assert!(
                copied.contains("No validation summary reported."),
                "{copied}"
            );
        }
        assert!(copied.contains("Changed files (1)"), "{copied}");
    }
}

#[test]
fn review_checkpoint_rejects_verdict_in_v3_artifact() {
    let (_temp, root) = temp_root();
    let run = seed_review_approval_run(
        &root,
        json!({
            "blockers": [{"impact":"high","issue":"README.md:1 gives the wrong command"}],
            "verdict": "pass"
        }),
    );
    let path = step_artifact_path(&run, "review");
    let artifact = fs::read(&path).unwrap();
    let metadata_path = task_metadata_path(&run.task_dir);
    let metadata = fs::read(&metadata_path).unwrap();
    let mut app = test_app(root);

    assert!(app.recent_task(run.metadata.id).is_none());
    app.open_task_tab(run.metadata.id);
    let error = app.error_message.as_deref().expect("unsupported review");
    let expected_path = path.as_str().replace('\\', "/");
    assert!(error.replace('\\', "/").contains(&expected_path), "{error}");
    assert!(error.contains("verdict"), "{error}");
    assert_eq!(fs::read(path).unwrap(), artifact);
    assert_eq!(fs::read(metadata_path).unwrap(), metadata);
}

#[test]
fn answered_live_question_does_not_hide_later_plan_approval_for_same_step() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    let task_id = uuid::Uuid::new_v4();
    let (answer_tx, mut answer_rx) = mpsc::unbounded_channel();
    seed_live_user_question(
        &mut app,
        task_key,
        task_id,
        answer_tx,
        "Clarify the plan.",
        vec![UserQuestionOption {
            label: "Use current plan".to_owned(),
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

    let _run = waiting_question_task_with_id(
        &root,
        Some(task_id),
        "test",
        "plan",
        "Approve the generated plan?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("Plan"));
    assert!(!text.contains("Plan Checkpoint"));
    assert!(!text.contains("Approve the generated plan?"));
    assert!(text.contains("Generated plan"));
}

#[tokio::test(flavor = "current_thread")]
async fn pressing_enter_on_plan_approval_resumes_detached_in_background() {
    check_plan_approval_resume(0);
    check_plan_approval_resume(1);
}

#[test]
fn continuing_active_review_checkpoint_replaces_waiting_active_task() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    let run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "review",
        "Approve the review?",
        UserQuestionPresentation::ReviewApproval {
            review_step: "review".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_review_artifact(&run, serde_json::json!({"blockers": []}));
    app.refresh_tasks();

    let (task_key, _tab_id) = seed_active_task_tab(&mut app, "checkpoint");
    if let Some(active) = app.active_tasks.get_mut(&task_key) {
        active.task_id = Some(run.metadata.id);
        active.task_dir = Some(run.task_dir.clone());
    }
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(&mut app) {
        tab.task_id = Some(run.metadata.id);
    }
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.progress.context = Some(crate::agent_progress::Context {
        used: 42,
        capacity: Some(100),
    });
    show_dashboard_for_modal(&mut app);
    let text = render_to_text(&mut app, 160, 40);
    assert!(text.contains("✓ Review passed"));
    assert!(text.contains("ctx 42%"), "{text}");

    app.handle_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.error_message.is_none());
    assert!(!app.active_tasks.contains_key(&task_key));
    assert!(!render_to_text(&mut app, 160, 40).contains("ctx 42%"));
    assert!(app.active_tasks.values().any(|active| {
        active.task_id == Some(run.metadata.id)
            && active.phase == super::super::scheduler::ActiveTaskPhase::Queued
            && active.progress.context.is_none()
    }));
}

#[test]
fn disabled_review_skips_text_only_reviewer_image_validation() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        r#"{
            "review": { "minimum_impact": "disabled" },
            "harness_profiles": {
                "review": { "harness": "antigravity", "model": "text-only" }
            },
            "roles": { "review": "review" }
        }"#,
    );
    let catalog = HarnessCatalog {
        harnesses: BTreeMap::from([(
            HarnessKind::Antigravity,
            HarnessCatalogEntry {
                models: vec![HarnessModel {
                    value: "text-only".to_owned(),
                    display: None,
                    is_default: false,
                    context_window_tokens: None,
                    input_modalities: Some(vec!["text".to_owned()]),
                    efforts: Vec::new(),
                    default_effort: None,
                    codex_fast: CodexFastCapability::Unknown,
                    codex_ultrafast: CodexFastCapability::Unknown,
                }],
                fallback_efforts: Vec::new(),
                ..Default::default()
            },
        )]),
    };
    crate::harness_catalog::save_tui_model_catalog(&root, &catalog).unwrap();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.composer.workflow_id = "plan_implement_review".to_owned();
    app.max_active_tasks = 0;
    app.add_composer_png_attachment(composer_png_attachment("image.png", 2, 1, 8))
        .unwrap();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(app.composer.image_attachments.len(), 0);
    let metadata = read_active_task_metadata(app.active_tasks.values().next().unwrap());
    assert_eq!(
        crate::task_options::review_minimum(&metadata),
        ReviewMinimum::Disabled
    );
    assert_eq!(metadata.input.unwrap().image_attachments.len(), 1);
}

#[test]
fn chat_header_approvals_pending_confirmation_and_review_precedence() {
    let (_temp, root) = temp_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(!header.contains("Full Access") && !header.contains("Ask the User"));
    assert!(header.contains("Loading approvals"), "{header}");
    app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
    app.seed_permission_preview(InteractiveHarness::Codex, InteractivePreset::Default);
    app.seed_permission_preview(InteractiveHarness::Codex, InteractivePreset::Plan);
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(header.trim_end().ends_with("Full Access"), "{header}");
    assert!(!header.contains(" / Full Access"), "{header}");
    app.composer.interactive_preset = InteractivePreset::Plan;
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(
        header.trim_end().ends_with("Plan / Ask the User"),
        "{header}"
    );
    assert!(!header.contains("Full Access"), "{header}");
    app.composer.interactive_preset = InteractivePreset::Default;

    app.composer.set_prompt("running".into());
    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &tx,
        &logs,
    )
    .unwrap();
    let id = app.active_pane_tab_id().unwrap();
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(!header.contains("Full Access"), "{header}");
    assert!(!header.contains("Auto ("), "{header}");
    app.handle_codex_session_event(
        id,
        CodexSessionEvent::Approval(header_approval(ApprovalPolicy::Auto)),
    );
    let header = running_chat_header_text(&mut app);
    assert!(
        header.trim_end().ends_with("Auto (Conservative)"),
        "{header}"
    );
    assert!(!header.contains("Full Access"), "{header}");

    app.composer.interactive_preset = InteractivePreset::Plan;
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(
        header.trim_end().ends_with("Plan / Auto (Conservative)"),
        "{header}"
    );
    app.set_chat_preset(InteractivePreset::Default);
    app.codex_session_tab_mut_by_id(id)
        .unwrap()
        .active_options
        .as_mut()
        .unwrap()
        .preset = InteractivePreset::Review;
    app.composer.interactive_preset = InteractivePreset::Plan;
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(
        header.trim_end().ends_with("Review / Auto (Conservative)"),
        "{header}"
    );
    assert!(!header.contains("Plan"), "{header}");
    app.codex_session_tab_mut_by_id(id).unwrap().status = CodexSessionStatus::Idle;
    app.codex_session_tab_mut_by_id(id).unwrap().active_options = None;
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(
        header.trim_end().ends_with("Plan / Ask the User"),
        "{header}"
    );
    app.set_chat_preset(InteractivePreset::Default);
    let header = composer_header_line_text(&mut app, 180, 30);
    assert!(header.trim_end().ends_with("Full Access"), "{header}");
}

#[test]
fn chat_header_right_aligns_modes_access_policies_and_review_for_all_providers() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let mut app = test_app(root);
        app.set_side_panel_visible(false);
        app.open_chat_draft(harness, InteractivePreset::Default, 0);

        // Default is implicit while the first approval preview loads.
        let buffer = render_to_buffer(&mut app, 200, 30);
        let area = app.layout.composer.unwrap();
        let header = buffer_row_text(&buffer, area.y, area.x, area.width);
        assert!(
            header.trim_start().starts_with(harness.label()),
            "{harness:?}: {header}"
        );
        assert!(header.ends_with("Loading approvals…"), "{header}");
        assert_no_interactive_difficulty_labels(&header);

        // Access alone is anchored to the right edge for every approval policy.
        for policy in [
            ApprovalPolicy::AskUser,
            ApprovalPolicy::Auto,
            ApprovalPolicy::ProviderAuto,
            ApprovalPolicy::FullAccess,
        ] {
            app.composer.chat_approval = Some(policy);
            app.seed_permission_preview(harness, InteractivePreset::Default);
            let buffer = render_to_buffer(&mut app, 200, 30);
            let area = app.layout.composer.unwrap();
            let header = buffer_row_text(&buffer, area.y, area.x, area.width);
            let label = if harness == InteractiveHarness::Copilot
                && policy == ApprovalPolicy::ProviderAuto
            {
                ApprovalPolicy::Auto.display_label()
            } else {
                policy.display_label()
            };
            assert!(
                header.trim_end().ends_with(label),
                "{harness:?} {policy:?}: {header}"
            );
            let (label_x, label_y) = text_position_in_row(&buffer, label, area.y)
                .unwrap_or_else(|| panic!("missing {label} in {header}"));
            assert_eq!(label_y, area.y);
            assert_eq!(
                label_x + super::super::display_width(label) as u16,
                area.right(),
                "{harness:?} {policy:?}: {header}"
            );
            assert!(!header.contains(&format!(" / {label}")), "{header}");
        }

        // Plan keeps its own policy and stays right-aligned.
        app.seed_permission_preview(harness, InteractivePreset::Plan);
        app.composer.chat_approval = None;
        app.composer.interactive_preset = InteractivePreset::Plan;
        let buffer = render_to_buffer(&mut app, 200, 30);
        let area = app.layout.composer.unwrap();
        let header = buffer_row_text(&buffer, area.y, area.x, area.width);
        assert!(
            header.trim_end().ends_with("Plan / Ask the User"),
            "{harness:?}: {header}"
        );
        let (plan_x, _) = text_position_in_row(&buffer, "Plan", area.y).unwrap();
        assert_eq!(
            plan_x + super::super::display_width("Plan / Ask the User") as u16,
            area.right(),
            "{harness:?}: {header}"
        );
        assert!(!header.contains("Read-Only") && !header.contains("Full Access"));

        // A running Review takes precedence and remains right-aligned.
        app.composer.interactive_preset = InteractivePreset::Default;
        let id = app.active_pane_tab_id().unwrap();
        {
            let tab = app.codex_session_tab_mut_by_id(id).unwrap();
            tab.status = CodexSessionStatus::Running;
            let mut options = codex_launch_options("");
            options.preset = InteractivePreset::Review;
            tab.active_options = Some(options);
            tab.active_turn_index = None;
        }
        let buffer = render_to_buffer(&mut app, 200, 30);
        let area = app.layout.composer.unwrap();
        let header = buffer_row_text(&buffer, area.y, area.x, area.width);
        assert!(
            header.trim_end().ends_with("Review"),
            "{harness:?}: {header}"
        );
        let (review_x, _) = text_position_in_row(&buffer, "Review", area.y).unwrap();
        assert_eq!(
            review_x + super::super::display_width("Review") as u16,
            area.right(),
            "{harness:?}: {header}"
        );
        assert!(!header.contains("Plan"), "{harness:?}: {header}");
    }
}

#[test]
fn codex_session_approval_approve_submits_selected_label() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel();

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Approve command?".to_owned(),
            options: vec![
                UserQuestionOption {
                    label: "Approve".to_owned(),
                    description: "allow it".to_owned(),
                    recommended: true,
                },
                UserQuestionOption {
                    label: "Deny".to_owned(),
                    description: "reject it".to_owned(),
                    recommended: false,
                },
            ],
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    render_to_text(&mut app, 100, 24);

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    let answer = answer_receiver.try_recv().unwrap();
    assert_eq!(answer.selected_index, 0);
    assert_eq!(answer.answer["answer"], "Approve");
    assert_eq!(answer.notes, None);
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_auto_approval_policy_resolves_allowlisted_command_without_prompt() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    let params = json!({ "command": "git status" });

    let approved = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 7,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 3,
            },
            base_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: None,
            app_tx,
        },
        method: "item/commandExecution/requestApproval",
        params: &params,
    })
    .await
    .unwrap();

    assert!(approved);
    let message = app_rx.try_recv().expect("approval policy output");
    assert!(matches!(
        message,
        TuiMessage::Session(TuiSessionMessage::CodexEvent {
            identity: CodexSessionTurnIdentity { tab_id: 7, turn_index: 1, turn_generation: 3, .. },
            event: CodexSessionEvent::Output { ref chunk },
        }) if chunk.contains("Codex approval approve:")
    ));
    assert!(app_rx.try_recv().is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_auto_approval_policy_prompts_when_decision_asks() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    let params = json!({ "command": "cargo test" });
    let approval = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 8,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 4,
            },
            base_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: None,
            app_tx,
        },
        method: "item/commandExecution/requestApproval",
        params: &params,
    });
    tokio::pin!(approval);

    let output = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before prompting: {result:?}"),
            message = app_rx.recv() => message.expect("approval policy output"),
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        output,
        TuiMessage::Session(TuiSessionMessage::CodexEvent {
            identity: CodexSessionTurnIdentity { tab_id: 8, turn_index: 1, turn_generation: 4, .. },
            event: CodexSessionEvent::Output { ref chunk },
        }) if chunk.contains("Codex approval ask:")
    ));
    let question = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before question: {result:?}"),
            message = app_rx.recv() => message.expect("approval question"),
        }
    })
    .await
    .unwrap();
    let TuiMessage::Session(TuiSessionMessage::CodexEvent {
        identity:
            CodexSessionTurnIdentity {
                tab_id: 8,
                turn_index: 1,
                turn_generation: 4,
                ..
            },
        event:
            CodexSessionEvent::UserQuestion {
                explain: None,
                kind,
                options: question_options,
                answer_sender,
                ..
            },
    }) = question
    else {
        panic!("expected Codex approval question");
    };
    assert_eq!(kind, HarnessQuestionKind::CodexAppServerApproval);
    assert_eq!(question_options[0].label, "Approve");
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: Vec::new(),
            answer: json!({ "answer": "Approve" }),
            notes: None,
        })
        .unwrap();

    assert!(approval.await.unwrap());
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_approval_ask_user_policy_prompts_even_for_allowlisted_command() {
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::AskUser);
    assert_codex_prompt(options, "item/commandExecution/requestApproval").await;
}

#[tokio::test]
async fn review_codex_only_prompts_for_classified_inspections() {
    let (_temp, root) = temp_git_root();
    let command = "item/commandExecution/requestApproval";
    let mut options = codex_launch_options("inspect");
    options.preset = InteractivePreset::Review;
    options.harness_options.approval_policy = Some(ApprovalPolicy::AskUser);
    assert_codex_prompt(options.clone(), command).await;
    for policy in [ApprovalPolicy::AskUser, ApprovalPolicy::Auto] {
        options.harness_options.approval_policy = Some(policy);
        for (method, params, allowed) in [
            (command, json!({"command": "git diff --stat"}), true),
            (command, json!({"command": "git remote -v"}), false),
            (command, json!({"command": "cargo test"}), false),
            (
                command,
                json!({"command": "git status", "additionalPermissions": {"network": true}}),
                false,
            ),
            (command, json!({"command": "git reset --hard"}), false),
            (
                "item/fileChange/requestApproval",
                json!({"path":"tracked.txt"}),
                false,
            ),
            (
                "item/permissions/requestApproval",
                json!({"permissions":{}}),
                false,
            ),
        ] {
            if allowed && policy == ApprovalPolicy::AskUser {
                continue;
            }
            let (app_tx, mut rx) = mpsc::unbounded_channel();
            let result = resolve_codex_session_approval(CodexSessionApprovalRequest {
                context: CodexSessionApprovalContext {
                    identity: CodexSessionTurnIdentity {
                        tab_id: 1,
                        session_id: uuid::Uuid::new_v4(),
                        turn_index: 0,
                        turn_generation: 1,
                    },
                    base_dir: &root,
                    options: &options,
                    cancellation_token: CancellationToken::new(),
                    output_buffer: None,
                    app_tx,
                },
                method,
                params: &params,
            });
            tokio::select! {
                biased;
                decision = result => assert_eq!(decision.unwrap(), allowed, "{method} {params}"),
                message = rx.recv() => panic!("Unexpected dialog for {method} {params}: {}", message.is_some()),
            }
        }
    }
}

#[tokio::test]
async fn review_elicitation_always_prompts() {
    for policy in [ApprovalPolicy::FullAccess, ApprovalPolicy::Auto] {
        let mut options = codex_launch_options("prompt");
        options.preset = InteractivePreset::Review;
        options.harness_options.approval_policy = Some(policy);
        assert_codex_prompt(options, "mcpServer/elicitation/request").await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn codex_session_approval_approves_selected_approve_with_notes() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::AskUser);
    let params = json!({ "command": "git status" });
    let approval = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 10,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 6,
            },
            base_dir: &root,
            options: &options,
            cancellation_token: CancellationToken::new(),
            output_buffer: None,
            app_tx,
        },
        method: "item/commandExecution/requestApproval",
        params: &params,
    });
    tokio::pin!(approval);

    let question = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before question: {result:?}"),
            message = app_rx.recv() => message.expect("approval question"),
        }
    })
    .await
    .unwrap();
    let TuiMessage::Session(TuiSessionMessage::CodexEvent {
        event: CodexSessionEvent::UserQuestion { answer_sender, .. },
        ..
    }) = question
    else {
        panic!("expected Codex approval question");
    };
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 0,
            selected_indices: Vec::new(),
            answer: json!({ "index": 1, "answer": "Deny" }),
            notes: Some("freeform notes".to_owned()),
        })
        .unwrap();

    assert!(approval.await.unwrap());
}

#[test]
fn codex_session_approval_display_includes_decision_and_notes() {
    let (_temp, root) = temp_root();
    let (mut app, _app_tx, _log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    session
        .semantic_transcript
        .push(codex_session_prompt_marker_event(1, "approve this").unwrap());
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    let options = vec![
        UserQuestionOption {
            label: "Approve".to_owned(),
            description: "allow it".to_owned(),
            recommended: true,
        },
        UserQuestionOption {
            label: "Deny".to_owned(),
            description: "reject it".to_owned(),
            recommended: false,
        },
    ];

    app.handle_codex_session_event(
        tab_id,
        CodexSessionEvent::UserQuestion {
            restored_indices: vec![],
            explain: None,
            question: "Approve command?".to_owned(),
            options: options.clone(),
            kind: HarnessQuestionKind::CodexAppServerApproval,
            answer_sender,
        },
    );
    let answer = HarnessLiveAnswer {
        selected_index: 0,
        selected_indices: Vec::new(),
        answer: json!({ "index": 1, "answer": "Deny" }),
        notes: Some("freeform notes".to_owned()),
    };
    let answer_text = crate::harness_adapters::codex_approval_answer_text(&answer, &options);
    app.answer_codex_session_user_question(tab_id, 1, answer, &answer_text)
        .unwrap();

    let text = render_to_text(&mut app, 100, 24);
    assert!(text.contains("> Approve"), "{text}");
    assert!(text.contains("Notes: freeform notes"), "{text}");
}

#[test]
fn review_detaches_only_on_submission_and_keeps_the_original_queue() {
    for harness in InteractiveHarness::all() {
        let (_tmp, root) = temp_git_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        let id = app.active_pane_tab_id().unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        app.composer.set_prompt("Plan changes".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
        let original = app.focused_chat().unwrap().session_id;
        let cwd = app.focused_chat().unwrap().cwd.clone();
        let pane = app.active_pane_id;
        app.composer.set_prompt("Next task".into());
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
            &tx,
            &logs,
        )
        .unwrap();
        let queued_prompt = app.focused_chat().unwrap().queued_turns[0].prompt.clone();
        app.add_composer_png_attachment(composer_png_attachment("review.png", 2, 1, 8))
            .unwrap();
        app.composer.set_prompt("/review".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        app.handle_key(esc, &tx, &logs).unwrap();
        assert_eq!(app.focused_chat().unwrap().session_id, original);
        assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
        assert_eq!(app.composer.image_attachments.len(), 1);
        assert!(app.composer.prompt.is_empty());
        app.composer.set_prompt(format!("/{}-review", harness.id()));
        app.handle_key(enter, &tx, &logs).unwrap();
        assert!(app.review_picker.is_some());
        assert_eq!(app.active_pane_tab_id(), Some(id));
        app.handle_key(enter, &tx, &logs).unwrap();
        let review_id = app.active_pane_tab_id().unwrap();
        assert_ne!(review_id, id);
        assert_eq!(app.active_pane_id, pane);
        assert!(app.pane_tree.pane_for_tab(id).is_none());
        let review = app.focused_chat().unwrap();
        assert_ne!(review.session_id, original);
        assert_eq!(review.cwd, cwd);
        assert_eq!(review.harness, harness);
        assert!(review.queued_turns.is_empty());
        assert!(app.interactive_sessions[1].linked_session.is_none());
        let launch = &app.captured_chat_launches.as_ref().unwrap()[1];
        assert_eq!(launch.review, Some(super::super::ReviewTarget::Current));
        assert_eq!(launch.image_attachments.len(), 1);
        assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
        assert_eq!(app.composer.prompt_history, ["Plan changes"]);
        app.handle_codex_session_event(review_id, CodexSessionEvent::PromptSent);
        assert_eq!(app.composer.prompt_history, ["Plan changes", "/review"]);
        app.open_interactive_session_card(original);
        let chat = app.focused_chat().unwrap();
        assert_eq!(chat.session_id, original);
        assert!(chat.status.is_running());
        assert_eq!(chat.queued_turns.len(), 1);
        assert_eq!(chat.queued_turns[0].prompt, queued_prompt);
        assert_eq!(chat.queued_turns[0].preset, InteractivePreset::Plan);
        assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
        assert!(!app.composer.has_chat_input());
    }
}

#[tokio::test]
async fn review_runs_while_original_codex_worker_is_checked_out() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_git_root();
    fs::write(root.join("tracked.txt"), "changed").unwrap();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    app.captured_chat_launches = Some(vec![]);
    app.composer.set_prompt("Original message".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    let owner = app
        .focused_chat()
        .unwrap()
        .codex_process_owner
        .clone()
        .unwrap();
    let _busy = owner.checkout().await.unwrap();
    app.captured_chat_launches = None;
    app.composer.set_prompt("/review".into());
    app.handle_key(enter, &tx, &logs).unwrap();
    app.handle_key(enter, &tx, &logs).unwrap();
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    assert_eq!(app.composer.prompt_history, ["/review"]);
    assert_eq!(
        app.interactive_sessions[0].status,
        InteractiveSessionStatus::Running
    );
}

#[tokio::test]
async fn review_clean_draft_stays_unsent() {
    for harness in InteractiveHarness::all() {
        let (_tmp, root) = temp_git_root();
        let mut app = test_app(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        let draft_id = app.active_pane_tab_id();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.composer.set_prompt("/review".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        while app.focused_chat().unwrap().status.is_running() {
            app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
        }
        assert_eq!(
            app.status_message.as_deref(),
            Some("No changes to review"),
            "{:?}",
            app.error_message
        );
        assert!(app.focused_chat().unwrap().is_draft);
        assert_eq!(app.active_pane_tab_id(), draft_id);
        assert!(app.composer.prompt.is_empty());
        assert_eq!(app.composer.prompt_history.last().unwrap(), "/review");
        assert!(app.interactive_sessions.is_empty());
        assert!(load_interactive_sessions(&root).unwrap().is_empty());
    }
}

#[test]
fn review_once_then_fix_in_same_chat() {
    for harness in InteractiveHarness::all() {
        let (_tmp, root) = writable_chat_root(harness);
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        app.composer.chat_approval = Some(ApprovalPolicy::Auto);
        let id = app.active_pane_tab_id().unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        app.composer.set_prompt("/review".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        for _ in 0..2 {
            let _guard = super::super::guarded_fs::forbid_io();
            let screen = render_to_text(&mut app, 110, 32);
            assert!(!screen.contains("Enter to review"));
            assert!(!screen.contains("Esc to cancel"));
            let shell = matches!(
                harness,
                InteractiveHarness::Muse | InteractiveHarness::Claude
            );
            let mut lines = screen.lines().skip((32 - if shell { 7 } else { 6 }) / 2);
            assert!(lines.next().unwrap().contains("Review"));
            if shell {
                assert!(lines.next().unwrap().contains("may change files"));
            }
            assert!(lines.next().unwrap().contains("Review current changes"));
            assert!(lines.nth(2).unwrap().contains("Custom review instructions"));
        }
        app.handle_key(enter, &tx, &logs).unwrap();
        let session = app.focused_chat().unwrap().session_id;
        let launch = &app.captured_chat_launches.as_ref().unwrap()[0];
        assert_eq!(launch.review, Some(super::super::ReviewTarget::Current));
        assert_eq!(
            launch.harness_options.codex_sandbox,
            (!matches!(
                harness,
                InteractiveHarness::Muse | InteractiveHarness::Claude
            ))
            .then_some(CodexSandboxMode::ReadOnly)
        );
        assert_eq!(
            launch.harness_options.approval_policy,
            Some(ApprovalPolicy::AskUser)
        );
        let index = app.focused_chat().unwrap().active_turn_index.unwrap();
        app.handle_codex_session_event(id, CodexSessionEvent::PromptSent);
        assert_eq!(app.composer.prompt_history.last().unwrap(), "/review");
        if harness == InteractiveHarness::Claude {
            app.composer.set_prompt("Check null handling".into());
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(app.interactive_sessions[0].turns[0].steering.is_empty());
            assert_eq!(app.focused_chat().unwrap().queued_turns.len(), 1);
            continue;
        }
        if harness == InteractiveHarness::OpenCode {
            app.composer.chat_approval = Some(ApprovalPolicy::FullAccess);
        }
        // The fake receiver has gone away. Late input must stay recoverable.
        app.composer.set_prompt("Check null handling".into());
        app.handle_key(enter, &tx, &logs).unwrap();
        assert!(app.opencode_view.is_none());
        assert!(app.focused_chat().unwrap().queued_turns.is_empty());
        app.handle_codex_session_event(
            id,
            CodexSessionEvent::Output {
                chunk: "1. First finding\n2. Second finding".into(),
            },
        );
        app.handle_codex_session_event(
            id,
            CodexSessionEvent::Finished {
                proposal: None,
                terminal: Box::new(InteractiveSessionTerminalResult::successful(
                    codex_session_tab_ref(&app, id).session_id,
                    index,
                    codex_session_tab_ref(&app, id).turn_generation,
                    None,
                    OffsetDateTime::now_utc(),
                    StepUsageMetrics::default(),
                    vec![],
                )),
            },
        );
        assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
        assert_eq!(
            load_tui_config(&root).0.composer.interactive_preset,
            InteractivePreset::Plan
        );
        assert_eq!(
            app.interactive_sessions[0].turns[0].steering[0].status,
            crate::acp::Delivery::NotSent
        );
        app.handle_key(
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
            &tx,
            &logs,
        )
        .unwrap();
        app.handle_key(enter, &tx, &logs).unwrap();
        assert_eq!(app.composer.prompt, "/review Check null handling");
        app.seed_permission_preview(harness, InteractivePreset::Review);
        let header = composer_header_line_text(&mut app, 180, 32);
        assert!(header.contains("Review / Ask the User"), "{header}");
        app.composer.set_prompt("Fix findings 1 and 2".into());
        if harness == InteractiveHarness::OpenCode {
            assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::FullAccess));
            app.handle_key(enter, &tx, &logs).unwrap();
            assert!(app.opencode_view.take().is_some());
            app.composer.chat_approval = Some(ApprovalPolicy::Auto);
        }
        app.handle_key(enter, &tx, &logs).unwrap();
        let fix = &app.captured_chat_launches.as_ref().unwrap()[1];
        assert_eq!(fix.preset, InteractivePreset::Default);
        assert_eq!(fix.prompt, "Fix findings 1 and 2");
        assert_eq!(
            fix.harness_options.approval_policy,
            Some(ApprovalPolicy::Auto)
        );
        if harness == InteractiveHarness::Codex {
            assert_eq!(app.composer.active_target_config().effort, None);
            let launches = app.captured_chat_launches.as_ref().unwrap();
            for (launch, effort) in [(&launches[0], "medium"), (fix, "low")] {
                let thread = codex_session_thread_start_params(&root, launch);
                let turn = codex_session_turn_start_params(&root, launch, "thread_fake").unwrap();
                assert_eq!(thread["config"]["model_reasoning_effort"], effort);
                assert_eq!(turn["effort"], effort);
                assert_eq!(
                    turn["collaborationMode"]["settings"]["reasoning_effort"],
                    effort
                );
            }
        }
        assert_ne!(
            fix.harness_options.codex_sandbox,
            Some(CodexSandboxMode::ReadOnly)
        );
        assert_eq!(app.focused_chat().unwrap().session_id, session);
        let buffer = render_to_buffer(&mut app, 120, 28);
        let area = app.layout.composer.unwrap();
        assert!(!buffer_row_text(&buffer, area.y, area.x, area.width).contains("Review"));
    }
}

#[tokio::test]
async fn review_picker_mouse_and_filter_are_disk_free() {
    let (_tmp, root) = temp_git_root();
    let mut app = test_app(root);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::Antigravity, InteractivePreset::Plan, 0);
    app.captured_chat_launches = Some(vec![]);
    let key = |app: &mut TuiApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
            .unwrap()
    };
    let click = |app: &mut TuiApp, label: &str| {
        let screen = render_to_text(app, 110, 32);
        let (y, line) = screen
            .lines()
            .enumerate()
            .find(|(_, s)| s.contains(label))
            .unwrap();
        let x = line[..line.find(label).unwrap()].chars().count();
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), x as u16, y as u16),
            &tx,
            &logs,
        )
        .unwrap();
    };
    app.composer.set_prompt("/review".into());
    key(&mut app, KeyCode::Enter);
    click(&mut app, "Review a specific commit");
    loop {
        let msg = receive_tui_message(&mut rx).await;
        let ready = matches!(msg, TuiMessage::ReviewRows(..));
        app.handle_tui_message(msg);
        if ready {
            break;
        }
    }
    for c in ['i', 'n'] {
        let _guard = super::super::guarded_fs::forbid_io();
        key(&mut app, KeyCode::Char(c));
        let screen = render_to_text(&mut app, 110, 32);
        assert!(screen.contains("Commit · Loading approvals…"), "{screen}");
        assert_no_interactive_difficulty_labels(&screen);
        assert!(screen.contains("initial"));
        assert!(screen.contains("Filter: i"));
        assert!(!screen.contains("Esc to go back"));
    }
    {
        let _guard = super::super::guarded_fs::forbid_io();
        key(&mut app, KeyCode::Char('z'));
        let screen = render_to_text(&mut app, 110, 32);
        assert!(screen.contains("No matches for inz"));
        assert!(!screen.contains("Esc to go back"));
    }
    key(&mut app, KeyCode::Esc);
    click(&mut app, "Custom review instructions");
    assert_eq!(app.composer.prompt, "/review ");
    assert_eq!(app.composer.interactive_preset, InteractivePreset::Plan);
    key(&mut app, KeyCode::Enter);
    click(&mut app, "Review current changes");
    assert_eq!(
        app.captured_chat_launches.as_ref().unwrap()[0].review,
        Some(super::super::ReviewTarget::Current)
    );
}

#[tokio::test]
async fn review_antigravity_full_access_persists_permission_without_dialog() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    let (_tmp, root) = temp_git_root();
    write_forgra_config(&root, REVIEW_FULL_CONFIG);
    fs::write(root.join("tracked.txt"), "changed").unwrap();
    fs::write(root.join("review-test"), "").unwrap();
    fs::write(root.join("full-review"), "").unwrap();
    let mut app = test_app(root.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (logs, _) = mpsc::unbounded_channel();
    app.open_chat_draft(InteractiveHarness::Antigravity, InteractivePreset::Plan, 0);
    app.composer.chat_approval = Some(ApprovalPolicy::AskUser);
    app.composer.set_prompt("/review".into());
    app.runtime_tx = Some(tx.clone());
    {
        let _guard = super::super::guarded_fs::forbid_io();
        assert!(render_to_text(&mut app, 150, 32).contains("Loading approvals"));
    }
    loop {
        let message = receive_tui_message(&mut rx).await;
        let ready = matches!(message, TuiMessage::PermissionPreview(_));
        app.handle_tui_message_with_sender(message, &tx);
        if ready {
            break;
        }
    }
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    for _ in 0..2 {
        for _ in 0..2 {
            let _guard = super::super::guarded_fs::forbid_io();
            assert!(render_to_text(&mut app, 150, 32).contains("Full Access"));
        }
        app.handle_key(enter, &tx, &logs).unwrap();
    }
    while app.focused_chat().unwrap().status.is_running() {
        app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
    }
    assert!(app.error_message.is_none(), "{:?}", app.error_message);
    let sessions = load_interactive_sessions(&root).unwrap();
    let approval = sessions[0].turns[0].approval.as_ref().unwrap();
    assert_eq!(approval.requested, ApprovalPolicy::FullAccess);
    assert_eq!(approval.effective, ApprovalPolicy::FullAccess);
    assert_eq!(
        approval.provider_sandbox.as_deref(),
        Some("--dangerously-skip-permissions")
    );
    assert_eq!(app.composer.chat_approval, Some(ApprovalPolicy::AskUser));
}

#[test]
fn review_scope_matches_provider_and_rejects_changed_or_malformed_grants() {
    let (_tmp, root) = temp_git_root();
    let (_other, other) = temp_git_root();
    let harness = InteractiveHarness::Codex;
    let config = REVIEW_FULL_CONFIG.replace("antigravity", "codex");
    write_forgra_config(&root, &config);
    write_forgra_config(&other, &config);
    let scope = super::super::ReviewScope::load(&root, harness, None).unwrap();
    assert!(!scope.trusted().unwrap());
    let settings = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    crate::codex_trust::trust_codex_profile(&root, &settings, "audit").unwrap();
    assert!(scope.trusted().unwrap());
    crate::codex_trust::revoke_codex_profile_trust(&root, "audit").unwrap();
    assert!(!scope.trusted().unwrap());
    assert!(scope.grant(&other).is_err());
    scope.grant(&root).unwrap();
    assert!(scope.trusted().unwrap());
    write_forgra_config(&root, REVIEW_FULL_CONFIG);
    assert!(scope.grant(&root).is_err());
    let changed = super::super::ReviewScope::load(&root, harness, None).unwrap();
    assert!(!changed.trusted().unwrap());
    let file = crate::codex_trust::trust_path_for_repo(&root)
        .unwrap()
        .with_file_name("forgra-review-trust.json");
    fs::write(&file, "{").unwrap();
    assert!(changed.trusted().is_err());
    assert!(changed.grant(&root).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "{");

    let mut app = test_app(root.clone());
    let mut profile = app.effective_role_profile(HarnessRole::ReviewHigh);
    profile.approval_policy = Some(ApprovalPolicy::Auto);
    app.set_role_profile(HarnessRole::ReviewHigh, profile);
    let saved = crate::harness_config::load_validated_forgra_config(&root).unwrap();
    assert_eq!(
        super::super::requested_review_policy(&saved),
        ApprovalPolicy::Auto
    );
    assert_eq!(
        super::super::ReviewScope::load(&root, harness, None)
            .unwrap_err()
            .to_string(),
        "Review approval changed"
    );
    write_forgra_config(&root, REVIEW_FULL_CONFIG);
    assert!(!changed.trusted().unwrap());
}

#[test]
fn review_cross_provider_consent_cancel_grant_revoke_and_outside_git() {
    for harness in [InteractiveHarness::Codex, InteractiveHarness::OpenCode] {
        let (_tmp, root) = temp_git_root();
        write_forgra_config(&root, REVIEW_FULL_CONFIG);
        let (mut app, tx, logs) = test_app_with_channels(root.clone());
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(harness, InteractivePreset::Default, 0);
        app.composer.chat_approval = Some(ApprovalPolicy::Auto);
        app.composer.set_prompt("/review inspect".into());
        app.seed_permission_preview(harness, InteractivePreset::Review);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let header = composer_header_line_text(&mut app, 180, 32);
            assert_no_interactive_difficulty_labels(&header);
            assert!(
                header.contains("Review / Trust required · Full Access"),
                "{header}"
            );
            assert_eq!(header.matches("Review").count(), 1, "{header}");
        }
        let key = |app: &mut TuiApp, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &tx, &logs)
                .unwrap();
        };
        key(&mut app, KeyCode::Enter);
        for _ in 0..2 {
            let _guard = super::super::guarded_fs::forbid_io();
            assert!(render_to_text(&mut app, 130, 32).contains("Trust Review Full Access"));
        }
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.composer.prompt, "/review inspect");
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        key(&mut app, KeyCode::Enter);
        assert!(render_to_text(&mut app, 130, 32).contains("> Cancel"));
        key(&mut app, KeyCode::Down);
        assert!(render_to_text(&mut app, 130, 8).contains("Resize to confirm"));
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert!(app.captured_chat_launches.as_ref().unwrap().is_empty());
        let dialog = render_to_text(&mut app, 240, 32);
        assert_no_interactive_difficulty_labels(&dialog);
        assert!(dialog.contains("> Cancel"));
        assert!(dialog.contains("can modify the actual checkout without tool prompts"));
        assert!(dialog.contains("Review profile audit"));
        assert!(dialog.contains(root.as_str()), "{dialog}");
        if harness == InteractiveHarness::OpenCode {
            assert!(dialog.contains("repository configuration and plugins"));
            assert!(dialog.contains("Primary agent default"));
        }
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        let launch = &app.captured_chat_launches.as_ref().unwrap()[0];
        assert!(launch.verify_permissions(&root).is_ok());
        if harness == InteractiveHarness::OpenCode {
            assert!(crate::opencode_trust::repo_is_trusted(&root));
            assert!(!crate::opencode_trust::launch_trust_for_repo(&root).full_access);
        }
        super::super::revoke_review(&root).unwrap();
        assert!(launch.verify_permissions(&root).is_err());

        let (_tmp, outside) = temp_root();
        write_forgra_config(&outside, REVIEW_FULL_CONFIG);
        let (mut app, tx, logs) = test_app_with_channels(outside);
        app.captured_chat_launches = Some(vec![]);
        app.open_chat_draft(harness, InteractivePreset::Default, 0);
        app.composer.set_prompt("/review inspect".into());
        app.seed_permission_preview(harness, InteractivePreset::Review);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let header = composer_header_line_text(&mut app, 220, 32);
            assert_no_interactive_difficulty_labels(&header);
            assert!(
                header.contains("Requested Full Access · outside Git"),
                "{header}"
            );
            assert!(header.ends_with("Review / Auto (Conservative)"), "{header}");
            assert_eq!(header.matches("Review").count(), 1, "{header}");
        }
        app.handle_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        let launch = &app.captured_chat_launches.as_ref().unwrap()[0];
        assert_eq!(
            launch.harness_options.approval_policy,
            Some(ApprovalPolicy::Auto)
        );
        assert_eq!(
            launch.harness_options.codex_sandbox,
            Some(CodexSandboxMode::ReadOnly)
        );
    }
}

#[tokio::test]
async fn review_provider_replay_and_default_permissions() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for harness in InteractiveHarness::all().filter(|harness| {
        !matches!(
            harness,
            InteractiveHarness::OpenCode | InteractiveHarness::Claude
        )
    }) {
        let (_tmp, root) = temp_git_root();
        fs::write(root.join("tracked.txt"), "changed").unwrap();
        fs::write(root.join("review-test"), "").unwrap();
        if harness == InteractiveHarness::Copilot {
            crate::copilot_trust::update(&root, false, false, false).unwrap();
        }
        let mut app = test_app(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (logs, _) = mpsc::unbounded_channel();
        app.open_chat_draft(harness, InteractivePreset::Plan, 0);
        if harness == InteractiveHarness::Copilot {
            app.composer.active_target_config_mut().model = Some("fixture".to_owned());
        }
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        for input in ["/review", "Fix findings 1 and 2", "/review", "/fresh"] {
            if input.starts_with("Fix") {
                let chat = app.focused_chat().unwrap();
                let reply = fs::read_to_string(&chat.markdown_log_path).unwrap();
                assert!(reply.contains("Second finding"), "{harness:?}: {reply}");
            }
            if input == "/fresh" {
                if harness == InteractiveHarness::Muse {
                    write_forgra_config(&root, REVIEW_FULL_CONFIG);
                }
                if harness == InteractiveHarness::Antigravity {
                    write_forgra_config(&root, REVIEW_FULL_CONFIG);
                    fs::write(root.join("full-review"), "").unwrap();
                }
                assert_eq!(app.interactive_sessions.len(), 2);
                assert_eq!(app.interactive_sessions[0].turns.len(), 2);
                assert_eq!(app.interactive_sessions[1].turns.len(), 1);
                assert!(app.interactive_sessions[1].linked_session.is_none());
                assert_eq!(
                    app.focused_chat().unwrap().session_id,
                    app.interactive_sessions[1].id
                );
            }
            app.composer.set_prompt(input.into());
            app.handle_key(enter, &tx, &logs).unwrap();
            if input == "/review" {
                app.handle_key(enter, &tx, &logs).unwrap();
            }
            while app.focused_chat().unwrap().status.is_running() {
                app.handle_tui_message_with_sender(receive_tui_message(&mut rx).await, &tx);
                if harness == InteractiveHarness::Muse
                    && app.pending_user_question_dialog().is_some()
                {
                    let text = render_to_text(&mut app, 120, 35);
                    assert!(text.contains("Grant permission"));
                    if !input.starts_with("Fix") {
                        assert!(!text.contains("Writable chat"), "{text}");
                        // The default Review requests shell access. /fresh
                        // replays Full Access Review, which also needs the
                        // Full Access chat grant.
                        match input {
                            "/review" => assert!(text.contains("unsandboxed-shell"), "{text}"),
                            "/fresh" => assert!(text.contains("chat-full-access"), "{text}"),
                            other => panic!("unexpected Muse consent for {other}: {text}"),
                        }
                    }
                    app.handle_key(
                        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
                        &tx,
                        &logs,
                    )
                    .unwrap();
                }
            }
            assert!(app.error_message.is_none(), "{:?}", app.error_message);
            assert_eq!(app.composer.interactive_preset, InteractivePreset::Default);
        }
        assert_eq!(
            app.focused_chat().unwrap().session_id,
            app.interactive_sessions[2].id
        );
        assert_eq!(
            app.interactive_sessions[2].linked_session,
            Some(app.interactive_sessions[1].id)
        );
        if harness == InteractiveHarness::Muse {
            let saved = load_interactive_sessions(&root).unwrap();
            let replay = saved
                .iter()
                .find(|r| r.id == app.interactive_sessions[2].id)
                .unwrap();
            let approval = replay.turns[0].approval.as_ref().unwrap();
            assert_eq!(approval.requested, ApprovalPolicy::FullAccess);
            assert_eq!(approval.effective, ApprovalPolicy::FullAccess);
            assert_eq!(approval.provider_setting, "allowAll");
            assert_eq!(approval.sandbox, CodexSandboxMode::ReadOnly);
            let sandbox = approval.provider_sandbox.as_deref().unwrap();
            assert!(sandbox.contains("writes false, shell true"));
            let reason = approval.reason.as_deref().unwrap();
            assert!(reason.contains(crate::muse_trust::SHELL_WARNING));
        }
        if harness == InteractiveHarness::Antigravity {
            let replay = &app.interactive_sessions[2].turns[0];
            assert_eq!(
                replay.approval.as_ref().unwrap().effective,
                ApprovalPolicy::FullAccess
            );
        }
        let requests = fs::read_to_string(root.join("requests.jsonl")).unwrap();
        let turns: Vec<_> = requests
            .lines()
            .filter(|l| l.contains("turn/start") || l.contains("session/prompt"))
            .collect();
        assert_eq!(turns.len(), 4);
        for i in [0, 2, 3] {
            assert!(turns[i].contains("Inspect all staged"));
            if harness == InteractiveHarness::Codex {
                assert!(turns[i].contains("readOnly"));
            }
        }
        assert!(turns[1].contains("Fix findings 1 and 2"));
        if harness == InteractiveHarness::Codex {
            assert!(turns[1].contains("workspaceWrite"));
        }
    }
}

#[test]
fn native_approval_chat_picker_cold_and_warm_render_is_disk_free() {
    for harness in InteractiveHarness::all() {
        let (_temp, root) = temp_root();
        let (mut app, tx, logs) = test_app_with_channels(root);
        app.open_chat_draft(harness, InteractivePreset::Default, 0);
        {
            let _guard = super::super::guarded_fs::forbid_io();
            for ch in "/approval".chars() {
                app.handle_key(
                    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
                    &tx,
                    &logs,
                )
                .unwrap();
            }
            app.handle_key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &tx,
                &logs,
            )
            .unwrap();
            for _ in 0..2 {
                let text = render_to_text(&mut app, 120, 30);
                assert!(
                    (text.contains("Auto (Native)") == (harness != InteractiveHarness::Copilot))
                        && text.contains("Use profile"),
                    "{text}"
                );
            }
        }
        let open = harness == InteractiveHarness::OpenCode;
        assert_eq!(
            render_to_text(&mut app, 120, 30).contains("Forget Full Access"),
            open
        );
        // With no explicit selection every provider starts on Use profile.
        for _ in 0..if harness == InteractiveHarness::Copilot {
            2
        } else {
            3
        } {
            app.handle_composer_popover_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        for provider in InteractiveHarness::all() {
            let opts = app.interactive_harness_options(provider, InteractivePreset::Default);
            assert_eq!(
                opts.approval_policy,
                Some(
                    if provider == InteractiveHarness::Copilot
                        || harness == InteractiveHarness::Copilot
                    {
                        ApprovalPolicy::Auto
                    } else {
                        ApprovalPolicy::ProviderAuto
                    }
                )
            );
        }
    }
}

#[test]
fn native_approval_review_replay_is_redacted_and_separate_from_execution() {
    let mut events = vec![];
    for status in ["inProgress", "approved", "denied", "timedOut", "aborted"] {
        let phase = if status == "inProgress" {
            "started"
        } else {
            "completed"
        };
        let p = json!({"threadId":"t","turnId":"u","reviewId":if status=="inProgress"{"approved"}else{status},"targetItemId":null,
            "review":{"status":status,"riskLevel":"high","rationale":"API_KEY=secretvalue"},"decisionSource":"policy","action":{"command":"cargo test"}});
        let raw = crate::codex_app_server::CodexAppServerMessage::parse_raw_json_rpc(
            json!({"method":format!("item/autoApprovalReview/{phase}"),"params":p}).to_string(),
        );
        assert!(!raw.raw().contains("secretvalue"));
        assert!(
            crate::harness_adapters::normalize_codex_jsonl_display_text(raw.raw())
                .unwrap()
                .contains("Auto-review")
        );
        events.push(
            crate::codex_semantic::codex_notification_transcript_event(
                &format!("item/autoApprovalReview/{phase}"),
                &p,
                "",
            )
            .unwrap(),
        );
    }
    let md = events
        .iter()
        .map(|event| crate::artifacts::encode_transcript_event(event).unwrap())
        .collect::<String>();
    assert!(!md.contains("secretvalue"));
    let replay = crate::artifacts::decode_transcript_events(&md)
        .unwrap()
        .unwrap();
    let view = render_semantic_transcript_with_options(
        &replay,
        &Default::default(),
        ThemePalette::default(),
        Default::default(),
    );
    assert!(!view.has_running_commands);
    assert_eq!(view.header_lines.len(), 4);
    let text = view.text.to_string();
    for label in ["approved", "denied", "timed out", "aborted"] {
        assert!(text.contains(&format!("Auto-review {label}")), "{text}");
    }
    assert!(!text.contains("pending"));
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    fs::write(&path, md).unwrap();
    let mut folds = TranscriptFoldState::default();
    let indexed = super::super::tasks::indexed_history(&path, &folds, false, None)
        .unwrap()
        .unwrap();
    assert_eq!(indexed.events.len(), replay.len());
    for (loaded, original) in indexed.events.iter().zip(&replay) {
        assert_eq!(loaded.body(), original.body());
    }
    let _guard = super::super::guarded_fs::forbid_io();
    let live = |events: &[crate::artifacts::TranscriptEvent], folds: &TranscriptFoldState| {
        render_semantic_at(
            events,
            folds,
            ThemePalette::default(),
            Default::default(),
            |i| 7 + i,
        )
    };
    let pending = live(&events[..1], &folds);
    folds.toggle(pending.header_lines[0].1);
    let completed = live(&events, &folds);
    assert!(completed.text.to_string().contains("Rationale"));
    assert_eq!(completed.header_lines[0], pending.header_lines[0]);
    let folds = folds.into_saved(&events, 7, &indexed.events, &indexed.event_offsets);
    let expanded = render_semantic_at(
        &indexed.events,
        &folds,
        ThemePalette::default(),
        Default::default(),
        |i| indexed.event_offsets[i],
    );
    assert_eq!(folds.selected, Some(expanded.header_lines[0].1));
    let text = expanded.text.to_string();
    assert!(
        text.contains("Rationale") && text.contains("Risk"),
        "{text}"
    );
    assert!(!text.contains("secretvalue"));
}

#[tokio::test]
async fn native_approval_codex_verifies_before_submission_and_resets_reviewer() {
    let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
    for case in [
        "ok",
        "missing",
        "reject",
        "unsafe",
        "other-root",
        "no-roots",
    ] {
        let (_temp, root) = temp_root();
        fs::write(root.join("native-policy"), case).unwrap();
        let mut app = test_app(root.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        for i in 0..if case == "ok" { 6 } else { 3 } {
            let mut launch = codex_launch_options("hello");
            if i == 4 {
                launch.preset = InteractivePreset::Plan;
            }
            launch.harness_options.approval_policy = Some(if i == 2 {
                ApprovalPolicy::Auto
            } else {
                ApprovalPolicy::ProviderAuto
            });
            if i == 0 {
                app.open_native_chat(InteractiveHarness::Codex, launch, &tx, None);
            } else {
                assert!(app.submit_focused_codex_session_turn(launch, &tx));
            }
            while app.focused_chat().unwrap().status.is_running() {
                let msg = receive_tui_message(&mut rx).await;
                app.handle_tui_message_with_sender(msg, &tx);
            }
            let log = fs::read_to_string(root.join("requests.jsonl")).unwrap();
            if matches!(case, "unsafe" | "other-root" | "no-roots") {
                assert!(!log.contains("turn/start"));
                break;
            }
            let calls = log
                .lines()
                .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
                .filter(|v| v["method"] == "turn/start")
                .collect::<Vec<_>>();
            assert_eq!(calls.len(), i + 1, "{log}");
            let native = !matches!(i, 2 | 4) && case == "ok";
            assert_eq!(
                calls[i]["params"]["sandboxPolicy"]["type"],
                if i == 4 { "readOnly" } else { "workspaceWrite" }
            );
            assert_eq!(
                calls[i]["params"]["approvalsReviewer"],
                if native { "auto_review" } else { "user" }
            );
            let approval = app.interactive_sessions[0].turns[i]
                .approval
                .as_ref()
                .unwrap();
            assert_eq!(approval.effective == ApprovalPolicy::ProviderAuto, native);
            if case != "ok" && i != 2 {
                assert!(approval.reason.is_some());
            }
        }
        if case == "ok" {
            app.composer.chat_approval = Some(ApprovalPolicy::ProviderAuto);
            app.persist_composer_config();
            let id = app.interactive_sessions[0].id;
            drop(app);
            let mut app = test_app(root.clone());
            app.interactive_sessions = load_interactive_sessions(&root).unwrap();
            app.open_interactive_session_card(id);
            assert_eq!(
                app.composer.chat_approval,
                Some(ApprovalPolicy::ProviderAuto)
            );
            assert_eq!(
                app.interactive_sessions[0].turns[0]
                    .approval
                    .as_ref()
                    .unwrap()
                    .effective,
                ApprovalPolicy::ProviderAuto
            );
        }
    }
}

#[test]
fn claude_cold_warm_typing_and_limits_are_disk_free() {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Claude, InteractivePreset::Default, 0);
    let _guard = super::super::guarded_fs::forbid_io();
    for width in [160, 120, 160] {
        app.handle_key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
            &tx,
            &logs,
        )
        .unwrap();
        app.sync_limit_relevance();
        let text = render_to_text(&mut app, width, 36);
        assert!(text.contains("Claude Code"), "{text}");
        assert!(app.limit_relevance.claude);
        assert!(!app.claude_limits.rows(0).is_empty());
    }
}
