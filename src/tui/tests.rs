mod antigravity;
mod antigravity_limits;
mod ask_chat;
mod backlog_items;
mod banked_reset;
mod charts_view;
mod chat;
mod chat_controls;
mod chat_fixtures;
mod composer;
mod composer_commands;
mod composer_editing;
mod configuration;
mod confirmations;
mod copilot_limits;
mod dashboard;
mod dashboard_actions;
mod dashboard_cards;
mod dialogs;
mod display_width;
mod explorer_trace;
mod feature_suggestions;
mod files;
mod git_actions;
mod git_diff;
mod git_history;
mod git_panel;
mod git_status;
mod global_defaults;
mod image_history;
mod input;
mod limit_fixtures;
mod limit_relevance;
mod limits;
mod model_picker;
mod muse_limits;
mod onboarding;
mod onboarding_fixtures;
mod opencode;
mod opencode_limits;
mod panes;
mod permissions;
mod plan_auxiliary;
mod plan_dialogs;
mod plan_visual;
mod previews;
mod progress_dialog;
mod project_picker;
mod provider_health;
mod question_dialogs;
mod queue_order;
mod rendering;
mod review_dialogs;
mod runtime;
mod scheduler;
mod scheduler_slots;
mod sessions;
mod settings;
mod startup;
mod step_preview;
mod subtask_details;
mod subtask_dialogs;
mod task_activity;
mod task_fixtures;
mod task_output;
mod terminal_input;
mod transcripts;
mod ui_preview;
mod ui_util;
mod workflow_editor;
mod workflow_fixtures;
mod workflow_profiles;
mod workspace;

use limit_fixtures::*;
use onboarding_fixtures::*;
use workflow_fixtures::*;

use task_fixtures::*;
pub(super) use task_fixtures::{
    codex_available_limit_entry, dashboard_harness_invocation_audit, waiting_question_task_with_id,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use portable_pty::PtySize;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier};
use serde_json::json;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use unicode_width::UnicodeWidthStr;

use crate::artifacts::{
    ArtifactStore, HarnessInvocationActual, HarnessInvocationAudit, HarnessInvocationStatus,
    StepAuxiliaryArtifact, StepAuxiliaryArtifactKind, StepExecutionRecord,
    StepHarnessInvocationSummary, StepStatus, StepTaskMetadata, StepUsageMetrics,
    TaskDeliveryOptions, TaskGitCommit, TaskKind, TaskMetadata, TaskParentSubtask, TaskStatus,
    TaskSubtaskRef, TaskSubtasks, TranscriptEvent, encode_transcript_event, forgra_root, read_json,
    set_before_persist_fault_hook, task_metadata_path, task_root, write_json,
};
use crate::crash::CrashSummary;
use crate::doctor::{DoctorReport, HarnessCapability, ToolCheck};
use crate::github::{GitHubPrMode, GitHubRepo};
use crate::harness_adapters::{
    ApprovalPolicy, CodexSandboxMode, CodexServiceTierOverride, FakeAction, FakeHarnessAdapter,
    HarnessAdapterMap, HarnessLiveAnswer, HarnessOptions, HarnessQuestionKind, HarnessTerminalSize,
    HarnessUserQuestion,
};
use crate::harness_catalog::{
    CodexFastCapability, HarnessCatalog, HarnessCatalogEntry, HarnessModel,
};
use crate::harness_config::{HarnessProfile, config_path as forgra_config_path};
use crate::queue::{
    QueueItem, QueueItemKind, QueueItemSource, QueueItemStatus, QueuePhase, QueueStore,
    QueueTaskDeliveryDestination,
};
use crate::rate_limits::{
    CODEX_FIVE_HOUR_WINDOW_MINS, CODEX_WEEKLY_WINDOW_MINS, ProviderRateLimitDetails,
    ProviderRateLimitWindow, parse_codex_rate_limit_payload,
};
use crate::task_runner::{StepSkillOverride, TaskControl, TaskEvent, TaskOptions};
use crate::test_support::{TestTempDir, temp_utf8_dir};
use crate::workflows::types::{
    CommitMessage, GateResult, GitConflictResolutionCheckpoint, HarnessImageAttachment,
    HarnessKind, HarnessRole, PermissionPosture, ReviewMinimum, RunTestsResult, Step,
    StepAutomationMode, StepMode, TaskAutomationMode, TestCommandResult, ToolSpec,
    UserQuestionOption, UserQuestionPresentation, WorkflowGraph, WorkflowInput,
};

use super::TuiApp;
use super::active_task::*;
use super::branch_picker::*;
use super::charts::*;
use super::codex_session::*;
use super::composer::*;
use super::config::*;
use super::dashboard::*;
use super::diff_view::*;
use super::explorer::*;
use super::git_panel::*;
use super::harness_limits::*;
use super::interactive::*;
use super::interactive_sessions::*;
use super::limit_forecast::*;
use super::messages::*;
use super::onboarding::*;
use super::output_buffer::*;
use super::owner::*;
use super::panes::*;
use super::process::*;
use super::projections::*;
use super::provider_health::*;
use super::pty_tab::*;
use super::runtime::handle_terminal_event_batch_direct;
use super::shared::soft_wrap_text_with_gutter;
use super::shell::*;
use super::state::*;
use super::syntax::*;
use super::tabs::*;
use super::task_labels::*;
use super::tasks::*;
use super::terminal::{WindowsVtInputConverter, draw_tui_frame};
use super::transcript::*;
use super::usage_limit_estimates::*;
use super::workspace_state::*;

fn task_title_test_graph(root: &Utf8Path) -> WorkflowGraph {
    crate::workflows::built_in_registry()
        .unwrap()
        .require("plan_implement_review")
        .unwrap()
        .graph(&WorkflowInput {
            user_prompt: "Render dashboard cards".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        })
        .unwrap()
}

fn assert_dashboard_connector_below(buffer: &Buffer, card: Rect, expected: &str) {
    let x = card.x + card.width / 2;
    let y = card.bottom();
    assert_eq!(buffer_column_text(buffer, y, x, 2), expected, "{card:?}");
    for row in [y, y + 1] {
        let cell = &buffer[(x, row)];
        assert_eq!(cell.fg, buffer[(card.x, card.y)].fg);
        assert!(cell.modifier.contains(Modifier::BOLD));
        assert!(!cell.modifier.contains(Modifier::DIM));
    }
}

fn click_dashboard_resume(
    app: &mut TuiApp,
    selection: TaskCardSelection,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    render_to_text(app, 120, 40);
    let resume = main_hit(app, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: owner,
                action: DashboardCardAction::Resume,
            } if *owner == selection
        )
    });
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            resume.area.x,
            resume.area.y,
        ),
        app_tx,
        log_tx,
    )
    .unwrap();
    render_to_text(app, 120, 40);
    assert_eq!(
        app.visible_dashboard_user_question_dialog_owner(),
        Some(selection)
    );
    assert!(!dashboard_action_hit_exists(
        app,
        selection,
        DashboardCardAction::Resume
    ));
}

fn conflict_resolution_task_output_run(root: &Utf8Path, files: &[(&str, &str)]) -> RecentTask {
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "review".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("01-review/output.json".to_owned()),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: Some(now),
        completed_at: Some(now),
    }];
    let resolver_artifact_paths = files
        .iter()
        .map(|(path, _)| *path)
        .filter(|path| path.starts_with("02-review-conflict-resolution/"))
        .map(str::to_owned)
        .collect();
    metadata.step_executions = vec![
        StepExecutionRecord {
            retry_cause: None,
            interactive_import: false,
            outcome: None,
            forecast: Vec::new(),
            requests: Vec::new(),
            transcripts: Default::default(),
            transcript_routes: Default::default(),
            review_effort: None,
            invocation: None,
            difficulty: None,
            labeling: None,
            ui_preview: None,
            sequence: 1,
            execution_dir: "01-review".to_owned(),
            step_id: "review".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            retry_cause: None,
            interactive_import: false,
            outcome: None,
            forecast: Vec::new(),
            requests: Vec::new(),
            transcripts: Default::default(),
            transcript_routes: Default::default(),
            review_effort: None,
            invocation: None,
            difficulty: None,
            labeling: None,
            ui_preview: None,
            sequence: 2,
            execution_dir: "02-review-conflict-resolution".to_owned(),
            step_id: "review_conflict_resolution".to_owned(),
            attempt: 1,
            role: Some(HarnessRole::ConflictResolution),
            display_label: Some("review-conflict-resolution".to_owned()),
            artifact_paths: resolver_artifact_paths,
            started_at: now,
            completed_at: Some(now),
        },
    ];
    let store = ArtifactStore::create(root, &metadata).unwrap();
    for (path, contents) in files {
        let path = store.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }
}

fn clear_panel_warnings(app: &mut TuiApp) {
    app.git_warning = None;
    app.config_warning = None;
    app.ui_state_warning = None;
    app.notifications.warning = None;
    app.workspace_owner_warning = None;
    app.model_catalog_warning = None;
    app.model_catalog_local_warning = None;
    app.provider_health.warning = None;
    app.harness_limits_warning = None;
    app.task_recovery_warning = None;
    app.projection_warning = None;
    app.project_warning = None;
    app.project_registry_warning = None;
    app.queue_warning = None;
    app.queue_notice_warning = None;
    app.backlog_warning = None;
    app.interactive_session_warning = None;
    app.crash_warning = None;
    app.worktree_warning = None;
    app.github_sync_warning = None;
    app.github_sync_feedback = None;
    app.tracker_claim_warning = None;
    app.tracker_create_warning = None;
    app.tracker_plan_sync_warning = None;
    app.tracker_label_sync_warning = None;
    app.last_tracker_sync_error = None;
    app.last_tracker_sync_status = None;
}

pub(super) fn connector_sync_entry(
    connector_id: &str,
    provider: crate::connectors::TrackerProvider,
    status: &str,
    error: Option<&str>,
    warnings: &[&str],
    imported: usize,
    updated: usize,
) -> crate::connectors::ConnectorSyncReport {
    crate::connectors::ConnectorSyncReport {
        connector_id: connector_id.to_owned(),
        provider,
        enabled: true,
        error: error.map(str::to_owned),
        imported,
        updated,
        removed: 0,
        ignored: 0,
        auto_started: 0,
        auto_start_failed: 0,
        auto_started_tasks: Vec::new(),
        warnings: warnings.iter().map(|warning| warning.to_string()).collect(),
        status: status.to_owned(),
    }
}

pub(super) fn send_tracker_sync(
    app: &mut TuiApp,
    manual: bool,
    result: Result<crate::connectors::ConnectorsSyncReport, String>,
) {
    app.handle_tui_message(TuiMessage::Backlog(TuiBacklogMessage::GitHubSync {
        manual,
        result,
    }));
}

async fn assert_codex_prompt(options: InteractiveLaunchOptions, method: &str) {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let params = json!({ "command": "git status" });
    let approval = resolve_codex_session_approval(CodexSessionApprovalRequest {
        context: CodexSessionApprovalContext {
            identity: CodexSessionTurnIdentity {
                tab_id: 9,
                session_id: uuid::Uuid::new_v4(),
                turn_index: 1,
                turn_generation: 5,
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
    tokio::pin!(approval);

    let mut question = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::select! {
            result = &mut approval => panic!("approval resolved before question: {result:?}"),
            message = app_rx.recv() => message.expect("approval question"),
        }
    })
    .await
    .unwrap();
    // The decision output chunk precedes the question.
    while !matches!(
        question,
        TuiMessage::Session(TuiSessionMessage::CodexEvent {
            event: CodexSessionEvent::UserQuestion { .. },
            ..
        })
    ) {
        question = app_rx.recv().await.expect("approval question");
    }
    let TuiMessage::Session(TuiSessionMessage::CodexEvent {
        identity:
            CodexSessionTurnIdentity {
                tab_id: 9,
                turn_index: 1,
                turn_generation: 5,
                ..
            },
        event:
            CodexSessionEvent::UserQuestion {
                explain: None,
                kind,
                answer_sender,
                ..
            },
    }) = question
    else {
        panic!("expected Codex approval question");
    };
    assert_eq!(kind, HarnessQuestionKind::CodexAppServerApproval);
    answer_sender
        .send(HarnessLiveAnswer {
            selected_index: 1,
            selected_indices: Vec::new(),
            answer: json!({ "index": 2, "answer": "Approve" }),
            notes: Some("approve".to_owned()),
        })
        .unwrap();

    assert!(!approval.await.unwrap());
    assert!(app_rx.try_recv().is_err());
}

struct RecordingWriter {
    written: Arc<Mutex<Vec<u8>>>,
}

impl Write for RecordingWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.written.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn recording_writer(written: Arc<Mutex<Vec<u8>>>) -> Arc<Mutex<Box<dyn Write + Send>>> {
    Arc::new(Mutex::new(Box::new(RecordingWriter { written })))
}

fn codex_session_tab_ref(app: &TuiApp, tab_id: u64) -> &CodexSessionTab {
    app.tabs
        .iter()
        .find_map(|tab| match &tab.kind {
            MainTabKind::CodexSession(session) if tab.id == tab_id => Some(session.as_ref()),
            _ => None,
        })
        .expect("Codex session tab")
}

pub(super) fn codex_session_stub(title: &str) -> CodexSessionTab {
    let cwd = crate::artifacts::current_utf8_dir().unwrap();
    let state_dir = cwd.clone();
    let markdown_log_path = forgra_root(&cwd)
        .join("codex-sessions")
        .join("stub-codex-session.md");
    let jsonl_log_path = forgra_root(&cwd)
        .join("codex-sessions")
        .join("stub-codex-session.jsonl");
    let (tx, _rx) = mpsc::unbounded_channel();
    CodexSessionTab {
        proposal: None,
        progress: Default::default(),
        is_draft: false,
        detached_by_clear: false,
        pending_first_send: None,
        ask: None,
        ask_role: HarnessRole::WorkflowAsk,
        ask_lock: None,
        harness: InteractiveHarness::Codex,
        project_environment: Default::default(),
        steer: None,
        active_options: None,
        acp_settings: None,
        acp_settings_live: false,
        active_quota_model: None,
        resolve_acp_defaults: false,
        acp_edits: HarnessOptions::default(),
        session_id: uuid::Uuid::new_v4(),
        title: title.to_owned(),
        cwd,
        state_dir,
        thread_id: Some("thread_stub".to_owned()),
        transcript: Vec::new(),
        raw_transcript_version: 0,
        transcript_overflow_bytes: 0,
        transcript_overflow_chunks: 0,
        history: None,
        ask_boundary: None,
        saved_ask_turns: 0,
        pending_history: None,
        reply: None,
        reply_request: None,
        history_request: None,
        pending_settings: None,
        restoring_history: false,
        transcript_only: false,
        history_error: None,
        semantic_transcript: BoundedSemanticBuffer::new(),
        semantic_transcript_version: 0,
        turn_body_bytes: 0,
        semantic_overflow: SemanticOverflowStats::default(),
        render_cache: None,
        output_buffer: shared_codex_session_output_buffer(0, markdown_log_path.clone(), tx),
        markdown_log_path,
        jsonl_log_path,
        status: CodexSessionStatus::Running,
        turn_generation: 1,
        active_tools: 0,
        active_turn_generation: Some(1),
        active_turn_index: None,
        cancellation_token: CancellationToken::new(),
        codex_process_owner: None,
        muse_worker: None,
        muse_snapshot: None,
        muse_background_active: false,
        pending_question_generation: None,
        muse_question_identity: None,
        muse_question_epoch: None,
        muse_question_unavailable: false,
        pending_question: None,
        opencode_host: None,
        opencode_closed_generation: 0,
        opencode_background: Default::default(),
        queued_turns: CodexQueuedTurns::new(),
        scroll: 0,
        follow_tail: true,
        pending_fold_reveal: None,
        pending_section_pin: None,
        pending_section_reload: false,
    }
}

fn codex_launch_options(prompt: &str) -> InteractiveLaunchOptions {
    InteractiveLaunchOptions {
        question_auto_answer: crate::harness_config::ModelQuestionMode::WaitForUser,
        skill_source: None,
        permissions: None,
        agent_selection: None,
        provider_command: false,
        text_files: vec![],
        review: None,
        compact: false,
        selections: None,
        native_thread: None,
        display_prompt: None,
        submitted: None,
        prompt: prompt.to_owned(),
        skill: None,
        preset: InteractivePreset::Default,
        harness_options: HarnessOptions::default(),
        image_attachments: Vec::new(),
    }
}

fn codex_session_pending_question_stub() -> CodexSessionPendingQuestion {
    let (answer_sender, _answer_receiver) = mpsc::unbounded_channel();
    CodexSessionPendingQuestion {
        restored_indices: vec![],
        explain: None,
        question: "Continue?".to_owned(),
        options: vec![UserQuestionOption {
            label: "Continue".to_owned(),
            description: String::new(),
            recommended: true,
        }],
        kind: HarnessQuestionKind::CodexAppServerUserInput,
        answer_sender,
    }
}

fn process_stub(root: &Utf8Path, title: &str) -> ProcessTab {
    let size = PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    };
    let transcript_path = terminal_transcript_dir(root).join("stub.log");
    let (tx, _rx) = mpsc::unbounded_channel();
    ProcessTab {
        title: title.to_owned(),
        command_line: title.to_owned(),
        cwd: root.to_path_buf(),
        transcript_path: transcript_path.clone(),
        output_buffer: shared_output_buffer(0, transcript_path, tx),
        parser: vt100::Parser::new(size.rows, size.cols, PROCESS_SCROLLBACK_LIMIT),
        writer: None,
        killer: None,
        master: None,
        status: PtyStatus::Running,
        drain_state: PtyDrainState::default(),
        scrollback: 0,
        size,
        refresh_git_on_exit: false,
        keep_open_on_success: false,
    }
}

pub(super) fn onboarding_doctor_report(harness: HarnessKind, available: bool) -> DoctorReport {
    DoctorReport {
        tools: Vec::new(),
        harnesses: vec![HarnessCapability {
            name: harness.harness_id().to_owned(),
            path: available.then(|| format!("{}-path", harness.harness_id())),
            available,
            version: available.then(|| format!("{} 1.0", harness.harness_id())),
            auth: "test auth".to_owned(),
            adapter: "test adapter".to_owned(),
        }],
        recent_crashes: Vec::new(),
    }
}

pub(super) fn test_app(root: Utf8PathBuf) -> TuiApp {
    let mut app = TuiApp::new(root).unwrap();
    app.refresh_tasks();
    app.refresh_queue_lightweight();
    app.refresh_project_state();
    app.project_warning = None;
    let repository = load_repository_index_projection(
        &app.base_dir,
        app.git_base_dir(),
        &app.git_status,
        Default::default(),
    );
    app.file_mention_candidates = repository.candidates.clone();
    app.explorer
        .replace_repository_index(repository.files.clone());
    app.repository_index_projection.publish_now(repository);
    app.repository_index_dirty = false;
    app.explorer_index_dirty = false;
    let (ui_state, _) = load_tui_state(&app.state_dir);
    apply_explorer_selection_workspace_state(&mut app.explorer, &ui_state, &app.state_dir);
    app.backlog_selected_line = ui_state.backlog_selected_line.unwrap_or(0);
    app.backlog_scroll = ui_state.backlog_scroll.unwrap_or(0);
    app.git_history_selected_line = ui_state.git_history_selected_line.unwrap_or(0);
    app.git_history_scroll = ui_state.git_history_scroll.unwrap_or(0);
    app.onboarding = None;
    app
}

fn show_dashboard_for_modal(app: &mut TuiApp) {
    app.open_core_tab(MainView::Dashboard);
}

fn test_app_with_channels(
    root: Utf8PathBuf,
) -> (
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    let (app_tx, log_tx) = test_channels();
    (test_app(root), app_tx, log_tx)
}

fn assert_same_path(actual: &Utf8Path, expected: &Utf8Path) {
    assert_eq!(
        fs::canonicalize(actual.as_std_path()).unwrap(),
        fs::canonicalize(expected.as_std_path()).unwrap()
    );
}

fn create_dir_symlink_if_supported(target: &Utf8Path, link: &Utf8Path) -> bool {
    match create_dir_symlink(target, link) {
        Ok(()) => true,
        Err(error) if symlink_setup_can_be_skipped(&error) => false,
        Err(error) => panic!("creating symlink {link} -> {target}: {error}"),
    }
}

fn create_file_symlink_if_supported(target: &Utf8Path, link: &Utf8Path) -> bool {
    match create_file_symlink(target, link) {
        Ok(()) => true,
        Err(error) if symlink_setup_can_be_skipped(&error) => false,
        Err(error) => panic!("creating symlink {link} -> {target}: {error}"),
    }
}

#[cfg(unix)]
fn create_dir_symlink(target: &Utf8Path, link: &Utf8Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target.as_std_path(), link.as_std_path())
}

#[cfg(unix)]
fn create_file_symlink(target: &Utf8Path, link: &Utf8Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target.as_std_path(), link.as_std_path())
}

#[cfg(windows)]
fn create_dir_symlink(target: &Utf8Path, link: &Utf8Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target.as_std_path(), link.as_std_path())
}

#[cfg(windows)]
fn create_file_symlink(target: &Utf8Path, link: &Utf8Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target.as_std_path(), link.as_std_path())
}

fn symlink_setup_can_be_skipped(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported
    ) || (cfg!(windows) && error.raw_os_error() == Some(1314))
}

fn seed_active_task_tab(app: &mut TuiApp, workflow_id: &str) -> (TaskKey, u64) {
    let task_key = app.allocate_task_key();
    let tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: Some(task_key),
        workflow_id: workflow_id.to_owned(),
        task_id: None,
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: false,
        follow_tail: true,
    }));
    app.active_tasks.insert(
        task_key,
        ActiveTask::running_for_test(
            workflow_id.to_owned(),
            Some(workflow_id.to_owned()),
            Some(tab_id),
            HarnessTerminalSize::default(),
            false,
        ),
    );
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    (task_key, tab_id)
}

fn seed_detached_active_task(
    app: &mut TuiApp,
    root: &Utf8Path,
    workflow_id: &str,
) -> (TaskKey, uuid::Uuid) {
    let task_key = app.allocate_task_key();
    let task_id = uuid::Uuid::new_v4();
    write_running_step_task(root, task_id, workflow_id);
    let task_dir = task_root(root, task_id);
    let mut active = ActiveTask::queued(
        task_id,
        task_dir,
        workflow_id.to_owned(),
        Some(workflow_id.to_owned()),
        None,
        HarnessTerminalSize::default(),
        true,
    );
    active.phase = super::scheduler::ActiveTaskPhase::Running;
    app.active_tasks.insert(task_key, active);
    app.selected_task_card = Some(TaskCardSelection::Active(task_key));
    (task_key, task_id)
}

fn send_step_started(app: &mut TuiApp, task_key: TaskKey, task_id: uuid::Uuid) {
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::StepStarted {
            task_id,
            step_id: "step".to_owned(),
            worktree: None,
            transcript_path: None,
            transcript_boundary: 0,
        },
    }));
}

pub(super) fn clear_startup_tab(app: &mut TuiApp) {
    if matches!(
        active_tab_kind(app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ) {
        app.close_active_tab();
    }
}

fn render_to_buffer(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
    let (buffer, _, _) = render_to_backend_state(app, width, height);
    buffer
}

fn render_file_tab_to_buffer(file: &mut FileTab, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let area = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    let options = TuiApp::markdown_preview_options_for_area(area, IconMode::Unicode);
    terminal
        .draw(|frame| {
            TuiApp::render_file_tab(frame, area, file, true, ThemePalette::default(), options);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

fn render_to_backend_state(
    app: &mut TuiApp,
    width: u16,
    height: u16,
) -> (Buffer, bool, (u16, u16)) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    draw_tui_frame(&mut terminal, app).unwrap();
    (
        terminal.backend().buffer().clone(),
        terminal.backend().cursor_visible(),
        terminal.backend().cursor_position().into(),
    )
}

pub(super) fn render_to_text(app: &mut TuiApp, width: u16, height: u16) -> String {
    let buffer = render_to_buffer(app, width, height);
    buffer_to_text(&buffer)
}

fn buffer_to_text(buffer: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn buffer_row_text(buffer: &Buffer, y: u16, x: u16, width: u16) -> String {
    (x..x.saturating_add(width))
        .map(|column| buffer[(column, y)].symbol())
        .collect::<String>()
}

fn buffer_fragment_style(buffer: &Buffer, line: &str, fragment: &str) -> (Color, Modifier) {
    let (x, y) = buffer_fragment_position(buffer, line, fragment);
    let cell = &buffer[(x, y)];
    (cell.fg, cell.modifier)
}

fn buffer_fragment_position(buffer: &Buffer, line: &str, fragment: &str) -> (u16, u16) {
    let fragment_offset = line
        .find(fragment)
        .unwrap_or_else(|| panic!("fragment {fragment:?} is not in line {line:?}"));
    for y in 0..buffer.area.height {
        let row = buffer_row_text(buffer, y, 0, buffer.area.width);
        let Some(line_offset) = row.find(line) else {
            continue;
        };
        let column = UnicodeWidthStr::width(&row[..line_offset.saturating_add(fragment_offset)]);
        return (
            u16::try_from(column).expect("test buffer column fits in u16"),
            y,
        );
    }
    panic!("buffer line not found: {line:?}");
}

fn row_containing(buffer: &Buffer, needle: &str) -> Option<u16> {
    (0..buffer.area.height)
        .find(|row| buffer_row_text(buffer, *row, 0, buffer.area.width).contains(needle))
}

fn buffer_area_text(buffer: &Buffer, area: Rect) -> String {
    (area.y..area.y.saturating_add(area.height))
        .map(|row| buffer_row_text(buffer, row, area.x, area.width))
        .collect::<Vec<_>>()
        .join("\n")
}

fn row_contains_running_status_icon(row: &str, mode: IconMode) -> bool {
    let icons: &[&str] = match mode {
        IconMode::Ascii => &["-", "\\", "|", "/"],
        IconMode::Unicode | IconMode::Nerd => &["◐", "◓", "◑", "◒"],
    };
    icons.iter().any(|icon| row.contains(icon))
}

fn buffer_column_text(buffer: &Buffer, y: u16, x: u16, height: u16) -> String {
    (y..y.saturating_add(height))
        .map(|row| buffer[(x, row)].symbol())
        .collect::<String>()
}

fn assert_button_focused(buffer: &Buffer, app: &TuiApp, area: Rect) {
    assert!(area.width > 0);
    let cell = &buffer[(area.x, area.y)];
    assert_eq!(cell.fg, app.palette.selection_fg);
    assert_eq!(cell.bg, app.palette.selection_bg);
    assert!(cell.modifier.contains(Modifier::BOLD));
}

fn confirmation_button_hit(app: &TuiApp, button: ConfirmationButton) -> ConfirmationButtonHit {
    app.layout
        .confirmation_button_hits
        .iter()
        .find(|hit| hit.button == button)
        .copied()
        .expect("confirmation button hit")
}

fn approval_button_hit(app: &TuiApp, button: ApprovalButton) -> ApprovalButtonHit {
    app.layout
        .approval_button_hits
        .iter()
        .find(|hit| hit.button == button)
        .copied()
        .expect("approval button hit")
}

fn approval_body_scroll(app: &TuiApp) -> usize {
    app.user_question_state
        .as_ref()
        .map(|state| state.approval_body_scroll)
        .unwrap_or(0)
}

fn onboarding_body_hit(app: &TuiApp) -> OnboardingBodyHit {
    app.layout.onboarding_body_hit.expect("onboarding body hit")
}

fn onboarding_body_scroll(app: &TuiApp) -> usize {
    app.onboarding
        .as_ref()
        .map(|onboarding| onboarding.body_scroll)
        .unwrap_or(0)
}

fn onboarding_popup_width(app: &TuiApp) -> u16 {
    onboarding_body_hit(app).body_area.width.saturating_add(6)
}

fn numbered_test_commands(count: usize) -> Vec<Vec<String>> {
    (1..=count)
        .map(|index| vec!["check".to_owned(), format!("{index:02}")])
        .collect()
}

fn test_command_progress_result(command: Vec<String>, success: bool) -> TestCommandResult {
    TestCommandResult {
        command,
        status_code: Some(if success { 0 } else { 1 }),
        success,
        stdout: String::new(),
        stderr: String::new(),
    }
}

fn numbered_plan_lines(count: usize) -> String {
    (1..=count)
        .map(|line| format!("- plan body line {line:03}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn composer_control_hit(app: &TuiApp, control: ComposerChip) -> ComposerControlHit {
    app.layout
        .composer_control_hits
        .iter()
        .find(|hit| hit.control == control)
        .cloned()
        .expect("composer control hit")
}

fn composer_workflow_field_hit(
    app: &TuiApp,
    step_id: &str,
    field: ComposerWorkflowField,
) -> ComposerWorkflowFieldHit {
    app.layout
        .composer_workflow_field_hits
        .iter()
        .find(|hit| hit.step_id == step_id && hit.field == field)
        .cloned()
        .expect("composer workflow field hit")
}

fn workflow_step_automation_override(
    app: &TuiApp,
    workflow_id: &str,
    step_id: &str,
) -> Option<StepAutomationMode> {
    app.workflow_overrides
        .get(workflow_id)
        .and_then(|steps| steps.get(step_id))
        .and_then(|override_config| override_config.automation)
}

fn active_tab_kind(app: &TuiApp) -> Option<&MainTabKind> {
    app.tabs.get(app.active_tab).map(|tab| &tab.kind)
}

fn semantic_text(text: &ratatui::text::Text<'static>) -> String {
    text.lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<Vec<_>>()
                .join("")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Debug, Clone, Copy)]
enum DiffSideForTest {
    Left,
    Right,
}

fn diff_document(
    root: &Utf8Path,
    status: GitFileStatus,
    path: &str,
    old_path: Option<&str>,
) -> GitDiffDocument {
    let content = load_git_diff_content(
        root,
        &GitChangeEntry {
            path: path.to_owned(),
            old_path: old_path.map(str::to_owned),
            status,
        },
    );
    match content {
        GitDiffContent::Diff(document) => (*document).clone(),
        other => panic!("expected diff document, got {other:?}"),
    }
}

fn assert_unreadable_git_diff_content(content: GitDiffContent, expected: &str) {
    let GitDiffContent::Unreadable(error) = content else {
        panic!("expected unreadable git diff content, got {content:?}");
    };
    assert!(error.contains(expected), "{error}");
}

fn assert_side_text(document: &GitDiffDocument, side: DiffSideForTest, expected: &[&str]) {
    let actual = document
        .rows
        .iter()
        .filter_map(|row| match side {
            DiffSideForTest::Left => row.left.as_ref(),
            DiffSideForTest::Right => row.right.as_ref(),
        })
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

fn synthetic_diff_document(left: &[&str], right: &[&str]) -> GitDiffDocument {
    let left = left
        .iter()
        .map(|line| (*line).to_owned())
        .collect::<Vec<_>>();
    let right = right
        .iter()
        .map(|line| (*line).to_owned())
        .collect::<Vec<_>>();
    GitDiffDocument {
        large: false,
        clean: false,
        newline_note: String::new(),
        left_title: "left.rs".to_owned(),
        right_title: "right.rs".to_owned(),
        left_path: Some(Utf8PathBuf::from("left.rs")),
        right_path: Some(Utf8PathBuf::from("right.rs")),
        rows: align_diff_lines(&left, &right),
    }
}

fn synthetic_diff_tab(document: GitDiffDocument) -> GitDiffTab {
    let mut tab = GitDiffTab::new(
        GitDiffTarget::Worktree(GitChangeEntry {
            path: "synthetic.rs".to_owned(),
            old_path: None,
            status: GitFileStatus::Unstaged,
        }),
        GitDiffContent::Diff(document.into()),
    );
    tab.prepare_syntax(ThemePalette::default());
    tab.title = "Diff: synthetic.rs".to_owned();
    tab
}

fn diff_line_for_test(number: usize, text: &str) -> DiffLine {
    DiffLine {
        number,
        text: text.to_owned(),
    }
}

fn git_diff_tabs(app: &TuiApp) -> Vec<&GitDiffTab> {
    app.tabs
        .iter()
        .filter_map(|tab| match &tab.kind {
            MainTabKind::GitDiff(diff) => Some(diff),
            _ => None,
        })
        .collect()
}

fn ctrl_key(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn main_hit(app: &TuiApp, matches: impl Fn(&MainContentHitKind) -> bool) -> MainContentHit {
    app.layout
        .main_content_hits
        .iter()
        .find(|hit| matches(&hit.kind))
        .cloned()
        .expect("main content hit")
}

fn main_hit_with_scope(
    app: &TuiApp,
    scope: TaskDetailHitScope,
    matches: impl Fn(&MainContentHitKind) -> bool,
) -> MainContentHit {
    app.layout
        .main_content_hits
        .iter()
        .find(|hit| hit.scope == scope && matches(&hit.kind))
        .cloned()
        .expect("main content hit")
}

fn dashboard_action_hit_exists(
    app: &TuiApp,
    expected_selection: TaskCardSelection,
    expected_action: DashboardCardAction,
) -> bool {
    app.layout.main_content_hits.iter().any(|hit| {
        matches!(
            hit.kind,
            MainContentHitKind::DashboardAction { selection, action }
                if selection == expected_selection && action == expected_action
        )
    })
}

fn popover_hit(app: &TuiApp, matches: impl Fn(&PopoverHitKind) -> bool) -> PopoverHit {
    app.layout
        .popover_hits
        .iter()
        .find(|hit| matches(&hit.kind))
        .cloned()
        .expect("popover hit")
}

fn text_position(buffer: &Buffer, text: &str) -> Option<(u16, u16)> {
    (0..buffer.area.height).find_map(|y| text_position_in_row(buffer, text, y))
}

fn text_position_in_row(buffer: &Buffer, text: &str, y: u16) -> Option<(u16, u16)> {
    // A cell can contain an entire grapheme, including variation selectors.
    let row = buffer_row_text(buffer, y, 0, buffer.area.width);
    let mut remaining = row.find(text)?;
    for x in 0..buffer.area.width {
        let bytes = buffer[(x, y)].symbol().len();
        if remaining < bytes {
            return Some((x, y));
        }
        remaining -= bytes;
    }
    None
}

fn test_queue_item(label: &str) -> QueueItem {
    let now = OffsetDateTime::UNIX_EPOCH;
    QueueItem {
        id: uuid::Uuid::new_v4(),
        kind: QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        status: QueueItemStatus::Pending,
        phase: QueuePhase::Queued,
        source: QueueItemSource::User {
            label: label.to_owned(),
        },
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        warnings: Vec::new(),
        prompt_snapshot: None,
        generated_commit_message: None,
        task_delivery_rehearsal: None,
        conflict_resolution: None,
        cancelled_by_user: false,
        ai_conflict_recovery_attempted: false,
        ai_conflict_recovery_conflicted_paths: Vec::new(),
        error: None,
        confirmed: false,
    }
}

fn write_task_delivery_queue_item(
    root: &Utf8Path,
    task_id: uuid::Uuid,
    status: QueueItemStatus,
) -> QueueItem {
    let store = QueueStore::new(root.to_path_buf());
    let mut item = test_queue_item("apply");
    item.kind = QueueItemKind::TaskDelivery {
        task_id,
        step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
        destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
    };
    item.source = QueueItemSource::Task { task_id };
    item.status = status;
    item.phase = task_delivery_queue_phase_for_status(status);
    store.write_item(&item).unwrap();
    item
}

fn task_delivery_queue_phase_for_status(status: QueueItemStatus) -> QueuePhase {
    match status {
        QueueItemStatus::Running => QueuePhase::ApplyingPatch,
        QueueItemStatus::Succeeded | QueueItemStatus::Reworked | QueueItemStatus::Cancelled => {
            QueuePhase::Completed
        }
        QueueItemStatus::Conflict => QueuePhase::ResolvingConflicts,
        _ => QueuePhase::Queued,
    }
}

async fn receive_tui_message(rx: &mut mpsc::UnboundedReceiver<TuiMessage>) -> TuiMessage {
    tokio::time::timeout(Duration::from_secs(30), rx.recv())
        .await
        .expect("timed out waiting for TUI message")
        .expect("TUI message channel closed")
}

async fn receive_and_handle_onboarding_test_run_finished(
    app: &mut TuiApp,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
) {
    loop {
        let message = receive_tui_message(rx).await;
        let finished = matches!(
            message,
            TuiMessage::Onboarding(TuiOnboardingMessage::TestRunFinished { .. })
        );
        app.handle_tui_message(message);
        if finished {
            break;
        }
    }
}

async fn wait_for_fake_calls(fake: &Arc<FakeHarnessAdapter>, expected: usize) {
    for _ in 0..100 {
        if fake.calls().len() >= expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "timed out waiting for {expected} fake harness call(s), got {:?}",
        fake.calls()
    );
}

fn passing_onboarding_test_command(root: &Utf8Path, name: &str) -> Vec<String> {
    write_onboarding_test_script(
        root,
        name,
        r#"@echo off
echo onboarding check passed
exit /b 0
"#,
        r#"echo "onboarding check passed"
exit 0
"#,
    )
}

fn long_running_onboarding_test_command(root: &Utf8Path, name: &str) -> Vec<String> {
    write_onboarding_test_script(
        root,
        name,
        r#"@echo off
echo onboarding long check started
ping -n 10 127.0.0.1 >NUL
echo onboarding long check finished
exit /b 0
"#,
        r#"echo "onboarding long check started"
sleep 10
echo "onboarding long check finished"
exit 0
"#,
    )
}

fn failing_onboarding_test_command(root: &Utf8Path, name: &str) -> Vec<String> {
    write_onboarding_test_script(
        root,
        name,
        r#"@echo off
echo onboarding check failed
echo onboarding check stderr 1>&2
exit /b 1
"#,
        r#"echo "onboarding check failed"
echo "onboarding check stderr" >&2
exit 1
"#,
    )
}

fn write_onboarding_test_script(
    root: &Utf8Path,
    name: &str,
    windows_body: &str,
    unix_body: &str,
) -> Vec<String> {
    if cfg!(windows) {
        let path = root.join(format!("{name}.cmd"));
        fs::write(&path, windows_body).unwrap();
        vec!["cmd".to_owned(), "/C".to_owned(), path.to_string()]
    } else {
        let path = root.join(format!("{name}.sh"));
        fs::write(&path, unix_body).unwrap();
        vec!["sh".to_owned(), path.to_string()]
    }
}

fn temp_root() -> (TestTempDir, Utf8PathBuf) {
    temp_utf8_dir()
}

fn write_tui_config(root: &Utf8Path, text: &str) {
    let path = tui_config_path(root);
    fs::create_dir_all(path.parent().expect("tui config path has parent")).unwrap();
    fs::write(path, text).unwrap();
}

fn write_forgra_config(root: &Utf8Path, text: &str) {
    let path = forgra_config_path(root);
    fs::create_dir_all(path.parent().expect("Forgra config path has parent")).unwrap();
    fs::write(path, text).unwrap();
}

pub(super) fn temp_git_root() -> (TestTempDir, Utf8PathBuf) {
    crate::test_support::materialize_git_seed(crate::test_support::fixtures::TUI_GIT_SEED)
}

fn test_channels() -> (
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    let (app_tx, _) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    (app_tx, log_tx)
}

fn finish_diff_loads(app: &mut TuiApp) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while app.loading_diffs() {
        assert!(Instant::now() < deadline);
        app.service_diffs();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn composer_header_line_text(app: &mut TuiApp, width: u16, height: u16) -> String {
    let text = render_to_text(app, width, height);
    let composer = app.layout.composer.expect("composer layout");
    text.lines()
        .nth(composer.y as usize)
        .unwrap_or("")
        .chars()
        .skip(composer.x as usize)
        .take(composer.width as usize)
        .collect()
}

fn branch_picker_test_anchor() -> Rect {
    Rect {
        x: 4,
        y: 13,
        width: 12,
        height: 1,
    }
}

fn git_history_test_file(
    status: GitCommitFileStatus,
    path: &str,
    old_path: Option<&str>,
) -> GitCommitFile {
    GitCommitFile {
        commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        short_commit: "aaaaaaa".to_owned(),
        parent: Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned()),
        parent_short: Some("bbbbbbb".to_owned()),
        path: path.to_owned(),
        old_path: old_path.map(str::to_owned),
        status,
    }
}
