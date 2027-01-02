use super::*;
use crate::tui::{AskKey, AskSession, TerminalTitleCounts, format_terminal_title};
use uuid::Uuid;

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

fn recent_workflow_task(root: &Utf8Path, status: TaskStatus, kind: TaskKind) -> RecentTask {
    let mut metadata =
        TaskMetadata::new("plan_implement_review", root.to_path_buf(), None, kind, 1);
    metadata.status = status;
    let task_dir = root.join(".forgra/tasks").join(metadata.id.to_string());
    RecentTask { metadata, task_dir }
}

fn restoring_blocked_workflow_task(root: &Utf8Path) -> RecentTask {
    let mut run = recent_workflow_task(root, TaskStatus::Blocked, TaskKind::Workflow);
    run.metadata.worktree_recovery = Some(crate::artifacts::BlockedWorktreeRecovery {
        folder: run.task_dir.join("recovery"),
        steps: Vec::new(),
        pending_release: None,
        release_step: None,
        restore_step: None,
        restore_in_progress: true,
    });
    run
}

fn chat_session_record(
    root: &Utf8Path,
    harness: InteractiveHarness,
    status: InteractiveSessionStatus,
) -> InteractiveSessionRecord {
    let mut record = InteractiveSessionRecord::new(
        harness,
        format!("{harness:?} chat"),
        root.to_path_buf(),
        None,
        vec![],
        vec![],
        1,
    );
    record.status = status;
    record
}

fn ask_session_for(task_id: Uuid) -> AskSession {
    AskSession {
        key: AskKey {
            task: task_id,
            sequence: 1,
        },
        settings: HarnessOptions::default(),
        thread_id: Some("ask-thread".to_owned()),
        first_turn: 0,
        launches: BTreeMap::new(),
        notices: BTreeMap::new(),
    }
}

fn push_chat_tab(app: &mut TuiApp, tab: CodexSessionTab, attach_to_pane: bool) -> u64 {
    if attach_to_pane {
        return app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    }
    let tab_id = app.next_tab_id;
    app.next_tab_id += 1;
    app.tabs.push(MainTab::new(
        tab_id,
        MainTabKind::CodexSession(Box::new(tab)),
    ));
    tab_id
}

fn chat_tab_with_harness(
    harness: InteractiveHarness,
    session_id: Uuid,
    status: CodexSessionStatus,
) -> CodexSessionTab {
    let mut tab = codex_session_stub(&format!("{harness:?} tab"));
    tab.harness = harness;
    tab.session_id = session_id;
    tab.status = status;
    tab
}

#[test]
fn footer_task_status_and_current_terminal_title_counts_include_all_running_chats_and_workflows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    // All 6 interactive harnesses:
    // - 3 present in both live tabs and interactive_sessions (must deduplicate)
    // - 2 present only as live tabs (not yet projected)
    // - 1 present only in interactive_sessions (no open tab)
    for harness in [
        InteractiveHarness::Codex,
        InteractiveHarness::Antigravity,
        InteractiveHarness::OpenCode,
    ] {
        let record = chat_session_record(&root, harness, InteractiveSessionStatus::Running);
        let tab = chat_tab_with_harness(harness, record.id, CodexSessionStatus::Running);
        push_chat_tab(&mut app, tab, true);
        app.interactive_sessions.push(record);
    }
    for harness in [InteractiveHarness::Copilot, InteractiveHarness::Muse] {
        let tab = chat_tab_with_harness(harness, Uuid::new_v4(), CodexSessionStatus::Running);
        push_chat_tab(&mut app, tab, true);
    }
    app.interactive_sessions.push(chat_session_record(
        &root,
        InteractiveHarness::Claude,
        InteractiveSessionStatus::Running,
    ));

    // Completed Ask workflow + running Ask continuation (must count once, not twice).
    let mut ask_workflow = recent_workflow_task(&root, TaskStatus::Completed, TaskKind::Workflow);
    ask_workflow.metadata.workflow_id = "ask".to_owned();
    let ask_task_id = ask_workflow.metadata.id;
    let mut ask_record = chat_session_record(
        &root,
        InteractiveHarness::Codex,
        InteractiveSessionStatus::Running,
    );
    ask_record.ask = Some(ask_session_for(ask_task_id));
    let mut ask_tab = chat_tab_with_harness(
        InteractiveHarness::Codex,
        ask_record.id,
        CodexSessionStatus::Running,
    );
    ask_tab.ask = Some(AskKey {
        task: ask_task_id,
        sequence: 1,
    });
    push_chat_tab(&mut app, ask_tab, true);
    app.interactive_sessions.push(ask_record);

    // Workflows: running, starting, restoring, live-running-before-projection, unprojected, queued, waiting-for-deps.
    let running_wf = recent_workflow_task(&root, TaskStatus::Running, TaskKind::Workflow);
    let starting_wf = recent_workflow_task(&root, TaskStatus::Queued, TaskKind::Workflow);
    let restoring_wf = restoring_blocked_workflow_task(&root);
    let running_stale_queued_wf =
        recent_workflow_task(&root, TaskStatus::Queued, TaskKind::Workflow);
    let queued_wf = recent_workflow_task(&root, TaskStatus::Queued, TaskKind::Workflow);
    let waiting_deps_wf = recent_workflow_task(
        &root,
        TaskStatus::WaitingForDependencies,
        TaskKind::Workflow,
    );
    app.recent_tasks = vec![
        ask_workflow,
        running_wf,
        starting_wf.clone(),
        restoring_wf.clone(),
        running_stale_queued_wf.clone(),
        queued_wf,
        waiting_deps_wf,
    ];

    let starting_key = app.allocate_task_key();
    let mut starting_active = ActiveTask::queued(
        starting_wf.metadata.id,
        starting_wf.task_dir.clone(),
        "plan_implement_review".into(),
        None,
        None,
        HarnessTerminalSize::default(),
        false,
    );
    starting_active.live_answer_sender = Some(mpsc::unbounded_channel().0);
    app.active_tasks.insert(starting_key, starting_active);

    let restoring_key = app.allocate_task_key();
    let mut restoring_active = ActiveTask::queued(
        restoring_wf.metadata.id,
        restoring_wf.task_dir.clone(),
        "plan_implement_review".into(),
        None,
        None,
        HarnessTerminalSize::default(),
        false,
    );
    restoring_active.live_answer_sender = Some(mpsc::unbounded_channel().0);
    app.active_tasks.insert(restoring_key, restoring_active);

    let stale_running_key = app.allocate_task_key();
    let mut stale_running_active = ActiveTask::queued(
        running_stale_queued_wf.metadata.id,
        running_stale_queued_wf.task_dir.clone(),
        "plan_implement_review".into(),
        None,
        None,
        HarnessTerminalSize::default(),
        false,
    );
    stale_running_active.phase = crate::tui::ActiveTaskPhase::Running;
    app.active_tasks
        .insert(stale_running_key, stale_running_active);

    let unprojected_key = app.allocate_task_key();
    app.active_tasks.insert(
        unprojected_key,
        ActiveTask::running_for_test(
            "plan_implement_review".into(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        ),
    );

    let counts = app.current_terminal_title_counts();
    assert_eq!(
        counts,
        TerminalTitleCounts {
            running: 12,
            queued: 2
        }
    );
    assert_eq!(
        format_terminal_title(counts),
        "Forgra \u{2014} 12 running, 2 queued"
    );
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 12".to_owned(), FooterTone::Accent))
    );
}

#[test]
fn footer_task_status_and_current_terminal_title_counts_exclude_non_running_and_chat_queue() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    // Hydrated queued workflow task (no worker started).
    let queued_wf = recent_workflow_task(&root, TaskStatus::Queued, TaskKind::Workflow);
    let queued_key = app.allocate_task_key();
    app.active_tasks.insert(
        queued_key,
        ActiveTask::queued(
            queued_wf.metadata.id,
            queued_wf.task_dir.clone(),
            "plan_implement_review".into(),
            None,
            None,
            HarnessTerminalSize::default(),
            false,
        ),
    );

    // WaitingForUser reserved workflow slot (worker exited, phase still Running).
    let waiting_wf = recent_workflow_task(&root, TaskStatus::WaitingForUser, TaskKind::Workflow);
    let waiting_key = app.allocate_task_key();
    let mut waiting_active = ActiveTask::queued(
        waiting_wf.metadata.id,
        waiting_wf.task_dir.clone(),
        "plan_implement_review".into(),
        None,
        None,
        HarnessTerminalSize::default(),
        false,
    );
    waiting_active.phase = crate::tui::ActiveTaskPhase::Running;
    waiting_active.worker_exited = true;
    waiting_active.reservation = Some(crate::tui::active_task::SlotReservation::Reserved);
    app.active_tasks.insert(waiting_key, waiting_active);

    // Even a WaitingForUser entry without worker_exited must not be counted as running.
    let waiting_wf_live =
        recent_workflow_task(&root, TaskStatus::WaitingForUser, TaskKind::Workflow);
    let waiting_live_key = app.allocate_task_key();
    let mut waiting_live_active = ActiveTask::queued(
        waiting_wf_live.metadata.id,
        waiting_wf_live.task_dir.clone(),
        "plan_implement_review".into(),
        None,
        None,
        HarnessTerminalSize::default(),
        false,
    );
    waiting_live_active.phase = crate::tui::ActiveTaskPhase::Running;
    app.active_tasks
        .insert(waiting_live_key, waiting_live_active);

    // SubtaskGroup aggregate parents never count.
    let group_running = recent_workflow_task(
        &root,
        TaskStatus::Running,
        TaskKind::SubtaskGroup {
            title: "group".to_owned(),
        },
    );
    let group_queued = recent_workflow_task(
        &root,
        TaskStatus::Queued,
        TaskKind::SubtaskGroup {
            title: "queued group".to_owned(),
        },
    );
    app.recent_tasks = vec![
        queued_wf,
        waiting_wf,
        waiting_wf_live,
        group_running,
        group_queued,
    ];

    // Draft chat tab never counts.
    let mut draft_tab = chat_tab_with_harness(
        InteractiveHarness::Codex,
        Uuid::new_v4(),
        CodexSessionStatus::Running,
    );
    draft_tab.is_draft = true;
    push_chat_tab(&mut app, draft_tab, true);

    // Finished Plan proposal chat tab never counts.
    let mut proposal_tab = chat_tab_with_harness(
        InteractiveHarness::Codex,
        Uuid::new_v4(),
        CodexSessionStatus::Idle,
    );
    proposal_tab.proposal = Some(crate::tui::shell::PlanProposal::new(
        1,
        "Proposed plan".to_owned(),
    ));
    push_chat_tab(&mut app, proposal_tab, true);

    // Failed live chat tab never counts.
    let failed_tab = chat_tab_with_harness(
        InteractiveHarness::Claude,
        Uuid::new_v4(),
        CodexSessionStatus::Failed("provider error".to_owned()),
    );
    push_chat_tab(&mut app, failed_tab, true);

    // empty_review record and terminal records never count.
    let mut empty_review = chat_session_record(
        &root,
        InteractiveHarness::Codex,
        InteractiveSessionStatus::Running,
    );
    empty_review.empty_review = true;
    app.interactive_sessions.push(empty_review);
    for status in [
        InteractiveSessionStatus::Completed,
        InteractiveSessionStatus::Failed,
        InteractiveSessionStatus::Killed,
    ] {
        app.interactive_sessions.push(chat_session_record(
            &root,
            InteractiveHarness::Copilot,
            status,
        ));
    }

    assert_eq!(
        app.current_terminal_title_counts(),
        TerminalTitleCounts {
            running: 0,
            queued: 1,
        }
    );
    assert_eq!(app.footer_field(FooterField::TaskStatus), None);

    // Clear queued workflow and add one running chat with queued follow-up prompts:
    // queued follow-ups remain outside the workflow-only queued counter.
    app.recent_tasks.clear();
    app.active_tasks.clear();
    let mut running_with_followups = chat_tab_with_harness(
        InteractiveHarness::Codex,
        Uuid::new_v4(),
        CodexSessionStatus::Running,
    );
    running_with_followups
        .queued_turns
        .push_back(codex_launch_options("follow up 1"));
    running_with_followups
        .queued_turns
        .push_back(codex_launch_options("follow up 2"));
    push_chat_tab(&mut app, running_with_followups, true);

    let counts = app.current_terminal_title_counts();
    assert_eq!(
        counts,
        TerminalTitleCounts {
            running: 1,
            queued: 0
        }
    );
    assert_eq!(format_terminal_title(counts), "Forgra \u{2014} 1 running");
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 1".to_owned(), FooterTone::Accent))
    );
}

#[test]
fn footer_task_status_and_current_terminal_title_counts_cover_questions_background_and_detached() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    // 1. Running chat paused on a live pending question.
    let mut question_tab = chat_tab_with_harness(
        InteractiveHarness::Codex,
        Uuid::new_v4(),
        CodexSessionStatus::Running,
    );
    question_tab.pending_question = Some(codex_session_pending_question_stub());
    let question_tab_id = push_chat_tab(&mut app, question_tab, true);
    assert_eq!(
        app.current_terminal_title_counts(),
        TerminalTitleCounts {
            running: 1,
            queued: 0
        }
    );
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 1".to_owned(), FooterTone::Accent))
    );
    app.tabs.retain(|tab| tab.id != question_tab_id);

    // 2. Idle OpenCode chat with background work, tools, or pending dialog.
    let opencode_record = chat_session_record(
        &root,
        InteractiveHarness::OpenCode,
        InteractiveSessionStatus::Completed,
    );
    let opencode_id = push_chat_tab(
        &mut app,
        chat_tab_with_harness(
            InteractiveHarness::OpenCode,
            opencode_record.id,
            CodexSessionStatus::Idle,
        ),
        true,
    );
    app.interactive_sessions.push(opencode_record);
    assert_eq!(app.current_running_count(), 0);

    app.codex_session_tab_mut_by_id(opencode_id)
        .unwrap()
        .opencode_background
        .active = true;
    assert_eq!(app.current_running_count(), 1);
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 1".to_owned(), FooterTone::Accent))
    );
    app.codex_session_tab_mut_by_id(opencode_id)
        .unwrap()
        .opencode_background
        .active = false;
    assert_eq!(app.current_running_count(), 0);

    app.codex_session_tab_mut_by_id(opencode_id)
        .unwrap()
        .opencode_background
        .tools = 2;
    assert_eq!(app.current_running_count(), 1);
    app.codex_session_tab_mut_by_id(opencode_id)
        .unwrap()
        .opencode_background
        .tools = 0;
    assert_eq!(app.current_running_count(), 0);

    app.codex_session_tab_mut_by_id(opencode_id)
        .unwrap()
        .opencode_background
        .dialogs
        .push_back(codex_session_pending_question_stub());
    assert_eq!(app.current_running_count(), 1);
    app.codex_session_tab_mut_by_id(opencode_id)
        .unwrap()
        .opencode_background
        .dialogs
        .clear();
    assert_eq!(app.current_running_count(), 0);

    // 3. Idle Muse chat with muse_background_active or busy/blocked snapshot.
    let muse_record = chat_session_record(
        &root,
        InteractiveHarness::Muse,
        InteractiveSessionStatus::Completed,
    );
    let muse_snapshot = Arc::new(Mutex::new(crate::muse::WorkerSnapshot::default()));
    let mut muse_tab = chat_tab_with_harness(
        InteractiveHarness::Muse,
        muse_record.id,
        CodexSessionStatus::Idle,
    );
    muse_tab.muse_snapshot = Some(muse_snapshot.clone());
    let muse_id = push_chat_tab(&mut app, muse_tab, true);
    app.interactive_sessions.push(muse_record);
    assert_eq!(app.current_running_count(), 0);

    app.codex_session_tab_mut_by_id(muse_id)
        .unwrap()
        .muse_background_active = true;
    assert_eq!(app.current_running_count(), 1);
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 1".to_owned(), FooterTone::Accent))
    );
    app.codex_session_tab_mut_by_id(muse_id)
        .unwrap()
        .muse_background_active = false;
    assert_eq!(app.current_running_count(), 0);

    muse_snapshot.lock().unwrap().background_active = true;
    assert_eq!(app.current_running_count(), 1);
    muse_snapshot.lock().unwrap().background_active = false;
    muse_snapshot.lock().unwrap().blocked = true;
    assert_eq!(app.current_running_count(), 1);
    muse_snapshot.lock().unwrap().blocked = false;
    assert_eq!(app.current_running_count(), 0);

    // 4. Detached running ACP tab (present in self.tabs, absent from pane_tree).
    let detached_acp_id = push_chat_tab(
        &mut app,
        chat_tab_with_harness(
            InteractiveHarness::Antigravity,
            Uuid::new_v4(),
            CodexSessionStatus::Running,
        ),
        false,
    );
    assert!(app.pane_tree.pane_for_tab(detached_acp_id).is_none());
    assert_eq!(app.current_running_count(), 1);
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 1".to_owned(), FooterTone::Accent))
    );
    app.codex_session_tab_mut_by_id(detached_acp_id)
        .unwrap()
        .status = CodexSessionStatus::Idle;
    assert_eq!(app.current_running_count(), 0);

    // 5. /clear-detached running tab alongside its replacement draft tab.
    let mut cleared_running = chat_tab_with_harness(
        InteractiveHarness::OpenCode,
        Uuid::new_v4(),
        CodexSessionStatus::Running,
    );
    cleared_running.detached_by_clear = true;
    let cleared_id = push_chat_tab(&mut app, cleared_running, false);
    let mut replacement_draft = chat_tab_with_harness(
        InteractiveHarness::OpenCode,
        Uuid::new_v4(),
        CodexSessionStatus::Idle,
    );
    replacement_draft.is_draft = true;
    push_chat_tab(&mut app, replacement_draft, true);
    assert_eq!(app.current_running_count(), 1);
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 1".to_owned(), FooterTone::Accent))
    );
    app.codex_session_tab_mut_by_id(cleared_id).unwrap().status = CodexSessionStatus::Idle;
    assert_eq!(app.current_running_count(), 0);
}

#[test]
fn footer_task_status_and_current_terminal_title_counts_reconcile_owning_and_passive_windows() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    assert!(app.owns_workspace());

    // Owning TUI: live owned tab state overrides a stale Running record in interactive_sessions.
    let stale_running = chat_session_record(
        &root,
        InteractiveHarness::Codex,
        InteractiveSessionStatus::Running,
    );
    let live_tab_id = push_chat_tab(
        &mut app,
        chat_tab_with_harness(
            InteractiveHarness::Codex,
            stale_running.id,
            CodexSessionStatus::Idle,
        ),
        true,
    );
    app.interactive_sessions.push(stale_running);
    assert_eq!(app.current_running_count(), 0);
    assert_eq!(app.footer_field(FooterField::TaskStatus), None);

    app.codex_session_tab_mut_by_id(live_tab_id).unwrap().status =
        CodexSessionStatus::Failed("interrupted".to_owned());
    assert_eq!(app.current_running_count(), 0);

    app.codex_session_tab_mut_by_id(live_tab_id).unwrap().status = CodexSessionStatus::Running;
    assert_eq!(app.current_running_count(), 1);
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 1".to_owned(), FooterTone::Accent))
    );

    // Passive TUI: read-only transcript tabs never mask running records in interactive_sessions.
    app.workspace_owner = None;
    app.tabs.retain(|tab| tab.id != live_tab_id);
    app.interactive_sessions.clear();

    let standalone_running = chat_session_record(
        &root,
        InteractiveHarness::Claude,
        InteractiveSessionStatus::Running,
    );
    let mut ask_running = chat_session_record(
        &root,
        InteractiveHarness::Muse,
        InteractiveSessionStatus::Running,
    );
    ask_running.ask = Some(ask_session_for(Uuid::new_v4()));
    let completed = chat_session_record(
        &root,
        InteractiveHarness::Codex,
        InteractiveSessionStatus::Completed,
    );
    let mut empty_review = chat_session_record(
        &root,
        InteractiveHarness::Copilot,
        InteractiveSessionStatus::Running,
    );
    empty_review.empty_review = true;

    let mut ro_standalone = chat_tab_with_harness(
        InteractiveHarness::Claude,
        standalone_running.id,
        CodexSessionStatus::Idle,
    );
    ro_standalone.transcript_only = true;
    push_chat_tab(&mut app, ro_standalone, true);

    let mut ro_ask = chat_tab_with_harness(
        InteractiveHarness::Muse,
        ask_running.id,
        CodexSessionStatus::Idle,
    );
    ro_ask.transcript_only = true;
    ro_ask.ask = ask_running.ask.as_ref().map(|a| a.key);
    push_chat_tab(&mut app, ro_ask, true);

    app.interactive_sessions = vec![standalone_running, ask_running, completed, empty_review];

    let counts = app.current_terminal_title_counts();
    assert_eq!(
        counts,
        TerminalTitleCounts {
            running: 2,
            queued: 0
        }
    );
    assert_eq!(format_terminal_title(counts), "Forgra \u{2014} 2 running");
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("running 2".to_owned(), FooterTone::Accent))
    );
}

#[test]
fn footer_task_status_fallback_when_no_tasks_or_chats_running() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    let queued = recent_workflow_task(&root, TaskStatus::Queued, TaskKind::Workflow);
    let completed = recent_workflow_task(&root, TaskStatus::Completed, TaskKind::Workflow);
    let waiting = recent_workflow_task(&root, TaskStatus::WaitingForUser, TaskKind::Workflow);
    let chat_record = chat_session_record(
        &root,
        InteractiveHarness::Codex,
        InteractiveSessionStatus::Completed,
    );
    let chat_id = chat_record.id;
    app.recent_tasks = vec![queued.clone(), completed.clone(), waiting.clone()];
    app.interactive_sessions = vec![chat_record];

    assert_eq!(app.current_running_count(), 0);

    app.selected_task_card = Some(TaskCardSelection::Recent(queued.metadata.id));
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("queued".to_owned(), FooterTone::Success))
    );

    app.selected_task_card = Some(TaskCardSelection::Recent(completed.metadata.id));
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("completed".to_owned(), FooterTone::Success))
    );

    app.selected_task_card = Some(TaskCardSelection::Recent(waiting.metadata.id));
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("waiting-for-user".to_owned(), FooterTone::Warning))
    );

    // Viewing an ActiveTask tab falls back to that task's status even when a chat card is selected.
    app.selected_task_card = Some(TaskCardSelection::Session(chat_id));
    let active_tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: None,
        task_id: Some(waiting.metadata.id),
        workflow_id: "plan_implement_review".to_owned(),
        selected_step: 0,
        follow_tail: true,
        output: TaskOutputViewState::saved_default(),
        output_selection_locked: false,
    }));
    app.activate_tab_by_id(active_tab_id);
    assert_eq!(
        app.footer_field(FooterField::TaskStatus),
        Some(("waiting-for-user".to_owned(), FooterTone::Warning))
    );

    // Returning to Dashboard with a standalone chat card selected omits TaskStatus.
    app.activate_tab_by_id(app.tabs[0].id);
    app.selected_task_card = Some(TaskCardSelection::Session(chat_id));
    assert_eq!(app.footer_field(FooterField::TaskStatus), None);

    // Focusing an idle standalone chat tab omits TaskStatus.
    let chat_tab_id = push_chat_tab(
        &mut app,
        chat_tab_with_harness(InteractiveHarness::Codex, chat_id, CodexSessionStatus::Idle),
        true,
    );
    app.activate_tab_by_id(chat_tab_id);
    assert_eq!(app.footer_field(FooterField::TaskStatus), None);
}

#[test]
fn footer_task_status_and_current_terminal_title_counts_perform_no_disk_io() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());

    let running_wf = recent_workflow_task(&root, TaskStatus::Running, TaskKind::Workflow);
    let starting_wf = recent_workflow_task(&root, TaskStatus::Queued, TaskKind::Workflow);
    let restoring_wf = restoring_blocked_workflow_task(&root);
    let queued_wf = recent_workflow_task(&root, TaskStatus::Queued, TaskKind::Workflow);
    app.recent_tasks = vec![
        running_wf,
        starting_wf.clone(),
        restoring_wf.clone(),
        queued_wf,
    ];

    let starting_key = app.allocate_task_key();
    let mut starting_active = ActiveTask::queued(
        starting_wf.metadata.id,
        starting_wf.task_dir.clone(),
        "plan_implement_review".into(),
        None,
        None,
        HarnessTerminalSize::default(),
        false,
    );
    starting_active.live_answer_sender = Some(mpsc::unbounded_channel().0);
    app.active_tasks.insert(starting_key, starting_active);

    let restoring_key = app.allocate_task_key();
    let mut restoring_active = ActiveTask::queued(
        restoring_wf.metadata.id,
        restoring_wf.task_dir.clone(),
        "plan_implement_review".into(),
        None,
        None,
        HarnessTerminalSize::default(),
        false,
    );
    restoring_active.live_answer_sender = Some(mpsc::unbounded_channel().0);
    app.active_tasks.insert(restoring_key, restoring_active);

    let live_chat = chat_tab_with_harness(
        InteractiveHarness::Codex,
        Uuid::new_v4(),
        CodexSessionStatus::Running,
    );
    push_chat_tab(&mut app, live_chat, true);

    let mut opencode_bg = chat_tab_with_harness(
        InteractiveHarness::OpenCode,
        Uuid::new_v4(),
        CodexSessionStatus::Idle,
    );
    opencode_bg.opencode_background.active = true;
    push_chat_tab(&mut app, opencode_bg, true);

    let mut muse_bg = chat_tab_with_harness(
        InteractiveHarness::Muse,
        Uuid::new_v4(),
        CodexSessionStatus::Idle,
    );
    muse_bg.muse_snapshot = Some(Arc::new(Mutex::new(crate::muse::WorkerSnapshot {
        background_active: true,
        ..Default::default()
    })));
    push_chat_tab(&mut app, muse_bg, true);

    // Owning mode cold + warm repaint under forbid_io().
    app.activate_tab_by_id(app.tabs[0].id);
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let counts = app.current_terminal_title_counts();
        assert_eq!(
            counts,
            TerminalTitleCounts {
                running: 6,
                queued: 1
            }
        );
        assert_eq!(
            app.footer_field(FooterField::TaskStatus),
            Some(("running 6".to_owned(), FooterTone::Accent))
        );
        let screen = render_to_text(&mut app, 180, 20);
        let footer = screen.lines().last().unwrap_or_default();
        assert!(footer.contains("running 6"), "{footer}");
        let screen_warm = render_to_text(&mut app, 180, 20);
        let footer_warm = screen_warm.lines().last().unwrap_or_default();
        assert!(footer_warm.contains("running 6"), "{footer_warm}");
    }

    // Passive mode with projected running records + read-only tab under forbid_io().
    app.workspace_owner = None;
    app.active_tasks.clear();
    let passive_chat = chat_session_record(
        &root,
        InteractiveHarness::Copilot,
        InteractiveSessionStatus::Running,
    );
    let mut passive_ask = chat_session_record(
        &root,
        InteractiveHarness::Claude,
        InteractiveSessionStatus::Running,
    );
    passive_ask.ask = Some(ask_session_for(Uuid::new_v4()));
    let mut ro_tab = chat_tab_with_harness(
        InteractiveHarness::Copilot,
        passive_chat.id,
        CodexSessionStatus::Idle,
    );
    ro_tab.transcript_only = true;
    push_chat_tab(&mut app, ro_tab, true);
    app.activate_tab_by_id(app.tabs[0].id);
    app.interactive_sessions = vec![passive_chat, passive_ask];

    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        // 1 projected Running wf + 2 passive running chats = 3 running, 2 queued (starting_wf + queued_wf).
        let counts = app.current_terminal_title_counts();
        assert_eq!(
            counts,
            TerminalTitleCounts {
                running: 3,
                queued: 2
            }
        );
        assert_eq!(
            app.footer_field(FooterField::TaskStatus),
            Some(("running 3".to_owned(), FooterTone::Accent))
        );
        let screen = render_to_text(&mut app, 180, 20);
        let footer = screen.lines().last().unwrap_or_default();
        assert!(footer.contains("running 3"), "{footer}");
    }
}

#[test]
fn tracker_claim_warning_renders_in_banner_and_footer_and_dismisses_cleanly() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);

    app.handle_tui_message(TuiMessage::Backlog(TuiBacklogMessage::ClaimFinished {
        source_chip: "lin ENG-42".to_owned(),
        result: Ok(crate::connectors::TrackerClaimReport {
            status_set: None,
            assigned_to: Some("Alice".to_owned()),
            warnings: vec!["No started state found".to_owned()],
        }),
    }));

    let warning = app
        .tracker_claim_warning
        .clone()
        .expect("tracker claim warning");
    assert!(warning.contains("lin ENG-42"), "{warning}");
    assert!(warning.contains("No started state found"), "{warning}");
    assert_eq!(
        app.footer_message(),
        Some((warning.clone(), FooterTone::Warning))
    );
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("No started state found"), "{text}");

    app.dismiss_warnings(&[WarningIdentity {
        source: WarningSource::TrackerClaim,
        message: warning.clone(),
        provider_check: None,
    }]);
    assert_eq!(
        app.dismissed_warnings.get(&WarningSource::TrackerClaim),
        Some(&warning)
    );

    // A new claim warning clears dismissal and re-surfaces.
    app.handle_tui_message(TuiMessage::Backlog(TuiBacklogMessage::ClaimFinished {
        source_chip: "gh#99".to_owned(),
        result: Err("claim thread failed".to_owned()),
    }));
    assert!(
        !app.dismissed_warnings
            .contains_key(&WarningSource::TrackerClaim)
    );
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("claim thread failed"), "{text}");
}

#[test]
fn tracker_plan_sync_warning_renders_in_banner_and_footer_and_dismisses_without_ui_io() {
    let (_temp, root) = temp_git_root();
    let mut app = test_app(root);
    let secret = "ghp_123456789012345678901234567890123456";

    app.handle_tui_message(TuiMessage::Backlog(TuiBacklogMessage::PlanSyncFinished {
        task_id: uuid::Uuid::new_v4(),
        source_chip: Some("gh#42".to_owned()),
        warnings: vec![format!("Failed to sync approved plan: HTTP 500 {secret}")],
    }));

    let warning = app
        .tracker_plan_sync_warning
        .clone()
        .expect("tracker plan sync warning");
    assert!(warning.contains("gh#42"), "{warning}");
    assert!(warning.contains("HTTP 500"), "{warning}");
    assert!(
        !warning.contains(secret),
        "secret must be redacted: {warning}"
    );
    assert_eq!(
        app.footer_message(),
        Some((warning.clone(), FooterTone::Warning))
    );
    let text = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 140, 30)
    };
    assert!(text.contains("Tracker plan sync warning (gh#42)"), "{text}");

    app.dismiss_warnings(&[WarningIdentity {
        source: WarningSource::TrackerPlanSync,
        message: warning.clone(),
        provider_check: None,
    }]);
    assert_eq!(
        app.dismissed_warnings.get(&WarningSource::TrackerPlanSync),
        Some(&warning)
    );
    assert_eq!(app.footer_message(), None);
    let dismissed = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 140, 30)
    };
    assert!(
        !dismissed.contains("Tracker plan sync warning (gh#42)"),
        "{dismissed}"
    );

    // A new plan sync warning clears dismissal and re-surfaces.
    app.handle_tui_message(TuiMessage::Backlog(TuiBacklogMessage::PlanSyncFinished {
        task_id: uuid::Uuid::new_v4(),
        source_chip: Some("lin ENG-7".to_owned()),
        warnings: vec!["Linear write forbidden".to_owned()],
    }));
    assert!(
        !app.dismissed_warnings
            .contains_key(&WarningSource::TrackerPlanSync)
    );
    let resurfaced = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_text(&mut app, 140, 30)
    };
    assert!(
        resurfaced.contains("Linear write forbidden"),
        "{resurfaced}"
    );
}

#[test]
fn start_anyway_confirmation_renders_over_backlog_detail_with_exact_button_hits() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let item_id = uuid::Uuid::new_v4();
    let detail_tab = app.push_tab(MainTabKind::BacklogDetail(BacklogDetailTab::new(
        item_id,
        "Blocked item".to_owned(),
        0,
    )));
    app.activate_tab_by_id(detail_tab);
    app.confirmation = Some((
        "Linear issue ENG-5 is 'In Progress' (assigned to Bob).\n\nStart locally anyway?"
            .to_owned(),
        ConfirmAction::StartTrackerBacklogAnyway {
            item_id,
            open_started_tab: Some(detail_tab),
        },
    ));

    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("[ Start anyway ]"), "{text}");
    assert!(text.contains("[ Cancel ]"), "{text}");
    assert_eq!(app.layout.confirmation_button_hits.len(), 2);
    assert_eq!(
        app.layout.confirmation_button_hits[0].button,
        ConfirmationButton::Confirm
    );
    assert_eq!(
        app.layout.confirmation_button_hits[0].area.width,
        "[ Start anyway ]".len() as u16
    );
    assert_eq!(
        app.layout.confirmation_button_hits[1].button,
        ConfirmationButton::Cancel
    );
    assert_eq!(
        app.layout.confirmation_button_hits[1].area.width,
        "[ Cancel ]".len() as u16
    );
}
