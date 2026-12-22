use super::*;

pub(super) fn chat_fold_agent_lines(prefix: &str, count: usize) -> String {
    let mut text = String::from("```\n");
    for index in 1..=count {
        text.push_str(&format!("{prefix} {index:02}\n"));
    }
    text.push_str("```\n");
    text
}

pub(super) fn chat_fold_tool_event(id: &str, name: &str, body: &str) -> TranscriptEvent {
    TranscriptEvent::tool_output(Some("acp/tool".into()), Some(name.into()), body.to_owned())
        .with_item_id(Some(id.into()))
        .with_status(Some("completed".into()))
}

pub(super) fn chat_fold_command_event(id: &str, command: &str, body: &str) -> TranscriptEvent {
    TranscriptEvent::tool_output(
        Some("item/completed".into()),
        Some("command".into()),
        body.to_owned(),
    )
    .with_item_id(Some(id.into()))
    .with_command(Some(command.into()))
    .with_status(Some("exit 0".into()))
}

pub(super) fn push_chat_fold_session(app: &mut TuiApp, mut session: CodexSessionTab) -> u64 {
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    app.activate_tab_by_id(id);
    app.focus_pane = FocusPane::Main;
    id
}

pub(super) fn chat_fold_body_area(app: &TuiApp, tab_id: u64) -> Rect {
    app.layout
        .codex_session_transcript_body_hits
        .iter()
        .find(|hit| hit.tab_id == tab_id)
        .map(|hit| hit.area)
        .expect("chat transcript body hit")
}

pub(super) fn chat_fold_range(app: &TuiApp, tab_id: u64, fold: FoldId) -> std::ops::Range<usize> {
    codex_session_tab_ref(app, tab_id)
        .render_cache
        .as_ref()
        .expect("chat render cache")
        .body
        .fold_row_range(fold)
        .expect("rendered fold range")
}

pub(super) fn click_chat_fold(app: &mut TuiApp, tab_id: u64, fold: FoldId) {
    let hit = app
        .layout
        .main_content_hits
        .iter()
        .find(|hit| {
            hit.tab_id == tab_id
                && matches!(hit.kind, MainContentHitKind::TranscriptFold(id) if id == fold)
        })
        .cloned()
        .expect("visible chat fold hit");
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Up(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
}

pub(super) fn reopened_chat_delay_setup(
    root: Utf8PathBuf,
    title: &str,
) -> (TuiApp, u64, uuid::Uuid, Vec<TranscriptEvent>) {
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tool = |body: &str| {
        TranscriptEvent::tool_output(
            Some("acp/tool".into()),
            Some("read_file".into()),
            body.to_owned(),
        )
        .with_item_id(Some("read".into()))
        .with_status(Some("completed".into()))
    };
    let padding = chat_fold_agent_lines("saved line", 30);
    let mut session = codex_session_stub(title);
    session.history = Some((
        1,
        SemanticTranscriptSource::from_replay(vec![
            TranscriptEvent::agent(padding.clone()),
            tool(""),
        ]),
    ));
    let request = uuid::Uuid::new_v4();
    session.history_request = Some((request, session.semantic_transcript_version));
    let id = push_chat_fold_session(&mut app, session);
    let mut folds = TranscriptFoldState::default();
    folds.toggle(FoldId::Group(1));
    app.transcript_fold_states.insert(id, folds);
    (
        app,
        id,
        request,
        vec![
            TranscriptEvent::agent(padding),
            tool(&"loaded detail line\n".repeat(30)),
        ],
    )
}

pub(super) fn check_streaming_tool_update(expanded: bool, with_assistant: bool) {
    let (_temp, root) = temp_root();
    let path = root.join("transcript.md");
    let mut writer = BatchedTranscriptWriter::new(fs::File::create(&path).unwrap());
    let tool = |id: &str, body: &str| {
        TranscriptEvent::tool_output(Some("acp/tool".into()), Some("read_file".into()), body)
            .with_item_id(Some(id.into()))
            .with_status(Some("completed".into()))
    };
    let mut folds = TranscriptFoldState::default();
    let mut saved = vec![tool("first", "original")];
    if with_assistant {
        saved.push(TranscriptEvent::agent("Before"));
    }
    if expanded {
        folds.toggle(FoldId::Group(0));
        folds.toggle(FoldId::Call(0));
    } else {
        saved.push(tool("first", "updated"));
    }
    for event in saved {
        writer
            .write_all(encoded_transcript(&event).as_bytes())
            .unwrap();
    }
    let history = || {
        super::super::tasks::indexed_history(&path, &folds, false, None)
            .unwrap()
            .unwrap()
    };
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let mut chat = codex_session_stub("stream");
    chat.history = Some((writer.boundary().unwrap(), history()));
    let request = uuid::Uuid::new_v4();
    chat.history_request = Some((request, 0));
    let buffer = chat.output_buffer.clone();
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(chat)));
    app.activate_tab_by_id(id);
    app.transcript_fold_states.insert(id, folds.clone());
    app.runtime_tx = Some(mpsc::unbounded_channel().0);
    let update = if expanded { "first" } else { "second" };
    for event in [tool(update, "updated"), TranscriptEvent::agent("After")] {
        writer
            .write_all(encoded_transcript(&event).as_bytes())
            .unwrap();
        push_persisted_event(&writer, &buffer, 1, event);
        let _guard = super::super::guarded_fs::forbid_io();
        app.drain_codex_session_output_buffer(id);
    }
    let published = (writer.boundary().unwrap(), history());
    let _guard = super::super::guarded_fs::forbid_io();
    let frame = |app: &mut TuiApp| {
        let screen = render_to_buffer(app, 120, 24);
        let mut area = app.layout.main_content.unwrap();
        area.y += 2;
        area.height -= 2;
        buffer_area_text(&screen, area)
    };
    let live = frame(&mut app);
    assert_eq!(live.contains("updated"), expanded, "{live}");
    assert!(live.contains("After"), "{live}");
    assert_eq!(
        live.contains("BeforeAfter"),
        expanded && with_assistant,
        "{live}"
    );
    assert_eq!(live, frame(&mut app));
    app.publish_chat_history(request, id, Ok(published));
    assert_eq!(live, frame(&mut app));
}

pub(super) fn check_plan_approval_resume(capacity: usize) {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = capacity;
    let mut run = waiting_question_task_with_id(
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
    run.metadata.set_test_graph(plan_approval_test_graph());
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 100, 30);
    assert!(text.contains("Plan Checkpoint"));

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let text = render_to_text(&mut app, 100, 30);

    assert!(!text.contains("Plan Checkpoint"));
    assert!(!active_tab_kind(&app).is_some_and(
        |kind| matches!(kind, MainTabKind::ActiveTask(tab) if tab.task_id == Some(run.metadata.id))
    ));
    let active = app
        .active_tasks
        .values()
        .find(|active| active.task_id == Some(run.metadata.id))
        .expect("resumed task is active");
    assert_eq!(
        active.phase,
        super::super::scheduler::ActiveTaskPhase::Queued
    );
    assert_eq!(active.tab_id, None);
    assert!(active.detached);
    assert!(app.active_tasks.values().any(|active| {
        active.task_id == Some(run.metadata.id)
            && active.phase == super::super::scheduler::ActiveTaskPhase::Queued
    }));
    let card = app.dashboard_cards().remove(0);
    assert_eq!(
        card.status,
        if capacity == 0 { "QUEUED" } else { "STARTING" }
    );
}

pub(super) fn check_saved_answer_resume(capacity: usize) {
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
                    {"label": "None of the above", "description": "", "recommended": false}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();

    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = capacity;
    app.selected_task_card = Some(TaskCardSelection::Recent(metadata.id));

    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    for ch in "custom guidance".chars() {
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

    let metadata = store.read_metadata().unwrap();
    let artifact = metadata
        .step("ask")
        .and_then(|step| step.artifact.as_deref())
        .expect("completed answer artifact");
    let answer: serde_json::Value = read_json(store.root().join(artifact)).unwrap();
    assert_eq!(answer["answer"], "None of the above");
    assert_eq!(answer["notes"], "custom guidance");
    assert!(app.pending_user_question_dialog().is_none());
    assert!(
        app.active_tasks
            .values()
            .any(|active| active.task_id == Some(metadata.id))
    );
    let card = app.dashboard_cards().remove(0);
    assert_eq!(
        card.status,
        if capacity == 0 { "QUEUED" } else { "STARTING" }
    );
}

pub(super) fn chat_worktree_dialog_rect(buffer: &Buffer) -> Rect {
    let title = " Chat worktree ";
    let title_width = super::super::display_width(title) as u16;
    let width = buffer.area.width;
    let height = buffer.area.height;
    let (title_col, top) = (0..height)
        .find_map(|y| {
            (0..width).find_map(|x| {
                if x + title_width > width {
                    return None;
                }
                let text: String = (x..x + title_width)
                    .map(|column| buffer[(column, y)].symbol())
                    .collect();
                (text == title).then_some((x, y))
            })
        })
        .expect("chat worktree dialog title");
    let left = title_col.saturating_sub(1);
    let right = (title_col..width)
        .find(|x| buffer[(*x, top)].symbol() == "┐")
        .expect("chat worktree dialog right border");
    let bottom = (top..height)
        .find(|y| buffer[(left, *y)].symbol() == "└")
        .expect("chat worktree dialog bottom border");
    Rect::new(
        left,
        top,
        right.saturating_sub(left) + 1,
        bottom.saturating_sub(top) + 1,
    )
}

pub(super) fn chat_worktree_dialog_rows(buffer: &Buffer, rect: Rect) -> Vec<String> {
    (rect.y..rect.y + rect.height)
        .map(|y| buffer_row_text(buffer, y, rect.x, rect.width))
        .collect()
}

pub(super) fn chat_worktree_dialog_text(buffer: &Buffer) -> String {
    chat_worktree_dialog_rows(buffer, chat_worktree_dialog_rect(buffer)).join("\n")
}

pub(super) async fn receive_chat_tree_update(
    app: &mut TuiApp,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
) {
    loop {
        let message = receive_tui_message(rx).await;
        let tree = matches!(message, TuiMessage::ChatTree(_));
        app.handle_tui_message(message);
        if tree {
            return;
        }
    }
}

pub(super) async fn open_chat_worktree_preview(
    app: &mut TuiApp,
    tx: &mpsc::UnboundedSender<TuiMessage>,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
) {
    app.open_tree(tx);
    assert!(app.tree.open);
    receive_chat_tree_update(app, rx).await;
    assert!(app.tree.open);
}

pub(super) fn rects_intersect(a: Rect, b: Rect) -> bool {
    a.x < b.x.saturating_add(b.width)
        && b.x < a.x.saturating_add(a.width)
        && a.y < b.y.saturating_add(b.height)
        && b.y < a.y.saturating_add(a.height)
}

pub(super) async fn app_with_dirty_chat_worktree_binding() -> (
    TempDir,
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedReceiver<TuiMessage>,
) {
    let (temp, root) = temp_git_root();
    let (mut app, _tx, _logs) = test_app_with_channels(root);
    app.open_chat_draft(InteractiveHarness::Codex, InteractivePreset::Default, 0);
    let (switch_tx, mut rx) = mpsc::unbounded_channel();
    open_chat_worktree_preview(&mut app, &switch_tx, &mut rx).await;
    app.tree_key(KeyCode::Enter);
    receive_chat_tree_update(&mut app, &mut rx).await;
    assert!(!app.tree.open);
    let slot = app.focused_chat().unwrap().cwd.clone();
    assert_ne!(slot, app.state_dir);
    fs::write(slot.join("committed.txt"), "local\n").unwrap();
    crate::git::run_git_at(&slot, ["add", "committed.txt"]).unwrap();
    crate::git::run_git_at(&slot, ["commit", "-m", "local"]).unwrap();
    fs::write(slot.join("dirty.txt"), "dirty\n").unwrap();
    (temp, app, switch_tx, rx)
}

pub(super) fn header_approval(
    policy: ApprovalPolicy,
) -> crate::harness_adapters::approval::Resolution {
    crate::harness_adapters::approval::Resolution {
        requested: policy,
        effective: policy,
        sandbox: CodexSandboxMode::WorkspaceWrite,
        provider_setting: "user".into(),
        reason: None,
        review_blocked: false,
        provider_sandbox: None,
    }
}

pub(super) fn running_chat_header_text(app: &mut TuiApp) -> String {
    let buffer = render_to_buffer(app, 180, 30);
    let area = app.layout.composer.unwrap();
    assert!(app.layout.progress_hits.is_empty());
    let (working_x, status_y) = text_position_in_row(&buffer, " Working", area.y)
        .expect("expected a live status without context");
    let status_x = working_x - 1;
    let status_width = 1 + super::super::display_width(" Working") as u16;
    assert_eq!(status_y, area.y);
    assert!(buffer_row_text(&buffer, status_y, status_x, status_width).ends_with(" Working"));
    buffer_row_text(&buffer, area.y, area.x, area.width)
}
