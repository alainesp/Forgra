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
mod dashboard;
mod dashboard_actions;
mod dashboard_cards;
mod dialogs;
mod display_width;
mod explorer_trace;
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
mod limits;
mod model_picker;
mod muse_limits;
mod onboarding;
mod onboarding_fixtures;
mod opencode;
mod opencode_limits;
mod panes;
mod permissions;
mod plan_dialogs;
mod previews;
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
pub(crate) use settings::save_low_automatic_split_thresholds;
mod settings_trust;
mod startup;
mod step_preview;
mod subtask_details;
mod subtask_dialogs;
mod task_activity;
mod task_fixtures;
mod task_output;
mod terminal_input;
mod transcripts;
mod ui_util;
mod workflow_editor;
mod workflow_fixtures;
mod workspace;

use limit_fixtures::*;
use onboarding_fixtures::*;
use workflow_fixtures::*;

use chat_fixtures::*;
use task_fixtures::*;
pub(super) use task_fixtures::{
    codex_available_limit_entry, dashboard_harness_invocation_audit, waiting_question_task_with_id,
};

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use camino::{Utf8Path, Utf8PathBuf};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use portable_pty::PtySize;
use ratatui::Terminal;
use ratatui::backend::{Backend, ClearType, TestBackend, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect, Size};
use ratatui::style::{Color, Modifier};
use serde_json::json;
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use unicode_width::UnicodeWidthStr;

use crate::artifacts::{
    ArtifactStore, HarnessInvocationActual, HarnessInvocationAudit, HarnessInvocationStatus,
    StepAuxiliaryArtifact, StepAuxiliaryArtifactKind, StepExecutionRecord,
    StepHarnessInvocationSummary, StepStatus, StepTaskMetadata, StepUsageMetrics,
    TaskDeliveryOptions, TaskGitCommit, TaskKind, TaskMetadata, TaskParentSubtask, TaskPullRequest,
    TaskStatus, TaskSubtaskRef, TaskSubtasks, TranscriptEvent, encode_transcript_event,
    forgra_root, read_json, set_before_persist_fault_hook, task_execution_file_path,
    task_metadata_path, task_root, tasks_root, worktree_pool_root, write_json,
};
use crate::connectors::{ConnectorAutoStartedTask, TrackerItemSource, TrackerProvider};
use crate::crash::CrashSummary;
use crate::doctor::{DoctorReport, HarnessCapability, ToolCheck};
use crate::git::{GitRepo, WorktreePruneReport};
use crate::github::{GitHubBacklogSource, GitHubPrMode, GitHubRepo, GitHubTaskSource};
use crate::harness_adapters::{
    ApprovalPolicy, CodexSandboxMode, CodexServiceTierOverride, FakeAction, FakeHarnessAdapter,
    HarnessAdapterMap, HarnessLiveAnswer, HarnessOptions, HarnessQuestionKind, HarnessTerminalSize,
    HarnessUserQuestion,
};
use crate::harness_catalog::{
    CatalogRefresh, CodexFastCapability, HarnessCatalog, HarnessCatalogEntry, HarnessModel,
};
use crate::harness_config::{HarnessProfile, config_path as forgra_config_path};
use crate::prompt_catalog::{PromptCatalog, PromptValues};
use crate::queue::{
    QueueBlockedItem, QueueConflictResolutionMetadata, QueueDrainBusy, QueueDrainReport, QueueItem,
    QueueItemKind, QueueItemSource, QueueItemStatus, QueuePhase, QueueStore,
    QueueTaskDeliveryDestination, QueueTaskDeliveryRehearsalMetadata, enqueue_git_command,
    enqueue_priority_git_command, enqueue_task_commit,
};
use crate::rate_limits::{
    CODEX_FIVE_HOUR_WINDOW_MINS, CODEX_WEEKLY_WINDOW_MINS, ProviderRateLimitDetails,
    ProviderRateLimitWindow, parse_codex_rate_limit_payload,
};
use crate::task_runner::{
    StepHarnessOverride, StepSkillOverride, TaskControl, TaskEvent, TaskOptions, TaskRunner,
};
use crate::test_support::{commit_all, copy_git_template, init_git_repo, temp_utf8_dir};
use crate::workflows::types::{
    AuditCodebaseFinding, AuditCodebaseModulesResult, AuditCodebasePromptResult,
    AuditCodebaseSummaryResult, AuditConfidence, CommitMessage, FeatureEvidence, FeatureSuggestion,
    FeatureSuggestionsResult, FindingLocation, GateResult, GitConflictResolutionCheckpoint,
    HarnessImageAttachment, HarnessKind, HarnessRole, ImplementationResult, PermissionPosture,
    ResearchEvidenceKind, ReviewMinimum, RunTestsResult, Step, StepAutomationMode, StepMode,
    TaskAutomationMode, TestCommandResult, ToolSpec, UserQuestionOption, UserQuestionPresentation,
    WorkflowGraph, WorkflowInput,
};

use super::TuiApp;
use super::active_task::*;
use super::agent_session::*;
use super::backlog::*;
use super::branch_picker::*;
use super::charts::*;
use super::clipboard::*;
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
use super::runtime::{
    COMPOSER_PASTE_ENTER_GUARD, ComposerPlainEnterPasteGuard, handle_terminal_event,
    handle_terminal_event_batch_direct,
};
use super::shared::soft_wrap_text_with_gutter;
use super::shell::*;
use super::state::*;
use super::tabs::*;
use super::task_labels::*;
use super::tasks::*;
use super::terminal::{WindowsVtInputConverter, draw_tui_frame};
use super::terminal_title::*;
use super::transcript::*;
use super::usage_limit_estimates::*;
use super::workflows::*;
use super::workspace_state::*;

fn drive_core_tab_key(
    app: &mut TuiApp,
    view: MainView,
    key: KeyEvent,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
) {
    let (log_tx, _) = mpsc::unbounded_channel();
    if app.active_core_view() != Some(view) {
        app.open_core_tab(view);
    }
    app.focus_pane = FocusPane::Main;
    app.handle_key(key, app_tx, &log_tx).unwrap();
}

fn persist_chat_record(
    root: &Utf8Path,
    harness: InteractiveHarness,
    title: &str,
    status: InteractiveSessionStatus,
) -> InteractiveSessionRecord {
    let transcript = interactive_transcript_dir(root).join(format!(
        "{}-{}.log",
        harness.id(),
        uuid::Uuid::new_v4()
    ));
    let mut record = InteractiveSessionRecord::new(
        harness,
        title.to_owned(),
        root.to_path_buf(),
        Some(transcript),
        Vec::new(),
        Vec::new(),
        7,
    );
    if status != InteractiveSessionStatus::Running {
        record.mark_terminal(status);
    }
    save_interactive_session(root, &record).unwrap();
    record
}

fn dashboard_session_favorite_hit(
    app: &TuiApp,
    scope: TaskDetailHitScope,
    session_id: uuid::Uuid,
    favorite: bool,
) -> MainContentHit {
    main_hit_with_scope(app, scope, |kind| {
        matches!(
            kind,
            MainContentHitKind::DashboardAction {
                selection: TaskCardSelection::Session(id),
                action: DashboardCardAction::Favorite(state),
            } if *id == session_id && *state == favorite
        )
    })
}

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

fn forecast_history_samples(run: &RecentTask) -> Vec<RecentTask> {
    // Forecasts deduplicate repeated snapshots of the same task.
    let mut history = vec![run.clone(); 5];
    for sample in &mut history {
        sample.metadata.id = uuid::Uuid::new_v4();
    }
    history
}

fn first_execution_folder(app: &mut TuiApp, id: u64) -> usize {
    app.task_output_state_for_tab(id)
        .unwrap()
        .entries
        .iter()
        .position(|entry| matches!(entry,TaskOutputEntry::Folder{key,..} if key=="exec:1"))
        .unwrap()
}

fn render_first_step_folder(app: &mut TuiApp, task_id: uuid::Uuid) -> String {
    app.open_task_tab(task_id);
    let id = app.active_pane_tab_id().unwrap();
    let first = first_execution_folder(app, id);
    let MainTabKind::Task(tab) = &mut app.tab_mut_by_id(id).unwrap().kind else {
        panic!("task tab")
    };
    tab.output.selected = first;
    tab.output.selected_key = None;
    render_to_text(app, 150, 32)
}

fn assert_task_status_palette(app: &mut TuiApp, label: &str, tone: FooterTone, blinking: bool) {
    let palette = app.palette;
    let color = palette.tone_color(tone);
    // In-memory fixture updates bypass projection publication and its cache invalidation.
    app.dashboard_frame_cache.clear();
    let _guard = super::guarded_fs::forbid_io();
    for _ in 0..2 {
        let buffer = render_to_buffer(app, 160, 32);
        let status =
            text_position(&buffer, label).unwrap_or_else(|| panic!("{}", buffer_to_text(&buffer)));
        assert_eq!(buffer[status].fg, color, "{label}");
        assert_eq!(app.footer_task_status(), Some((label.to_lowercase(), tone)));
        let run = &app.recent_tasks[0];
        if run.metadata.steps[0].attempts > 1 && label == "APPLYING" {
            let step = text_position(&buffer, "step").unwrap();
            assert_eq!(buffer[step].fg, palette.warning);
        }
        let queue = app.task_delivery_queue_presentation_for_run(run);
        for selected in [false, true] {
            for phase in [false, true] {
                let style = app.dashboard_card_border_style(
                    queue,
                    Some(run),
                    selected,
                    run.metadata.status == TaskStatus::Running,
                    phase,
                );
                let expected = match (blinking, phase) {
                    (true, true) => palette.accent,
                    (true, false) => palette.border,
                    _ => color,
                };
                assert_eq!(style.fg, Some(expected), "{label} {selected} {phase}");
            }
        }
    }
}

fn send_rate_limit(
    app: &mut TuiApp,
    task_key: TaskKey,
    step_id: &str,
    started_at: Option<Instant>,
) {
    let message = TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: TaskEvent::Harness(crate::harness_adapters::HarnessStreamEvent::RateLimit {
            step_id: step_id.into(),
            started_at,
        }),
    });
    assert!(message.effects().redraw);
    app.handle_tui_message(message);
}

fn running_step_task_for_idle_test(
    app: &mut TuiApp,
    root: &Utf8Path,
    workflow_id: &str,
) -> (TaskKey, RecentTask) {
    let mut run = dashboard_recent_task(root, workflow_id, TaskStatus::Running);
    run.metadata.steps[0].status = StepStatus::Running;
    let task_dir = task_root(root, run.metadata.id);
    fs::create_dir_all(&task_dir).unwrap();
    write_json(task_metadata_path(&task_dir), &run.metadata).unwrap();
    let key = insert_scheduler_task(app, &run, super::scheduler::ActiveTaskPhase::Running);
    app.refresh_tasks();
    (key, run)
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

fn assert_review_spacer(app: &TuiApp, buffer: &Buffer) {
    let hit = app.layout.approval_body_hit.as_ref().unwrap();
    let row = hit.body_area.bottom();
    assert_review_gap(buffer, hit.body_area, row);
    assert_eq!(hit.effort_button.unwrap().y, row + 1);
    assert_eq!(text_position(buffer, "Rework with").unwrap().1, row + 1);
}

fn assert_review_gap(buffer: &Buffer, area: Rect, y: u16) {
    for x in area.x..area.right() {
        assert_eq!(buffer[(x, y)].symbol(), " ");
        assert_eq!(buffer[(x, y)].bg, Color::Reset);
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

fn use_commit_context_template(root: &Utf8Path) {
    let mut catalog = PromptCatalog::load_from_owner(root).unwrap();
    let id = "tui.git.commit_generation";
    let template = "Commit details\n{{commit_context}}";
    let warnings = catalog.validate_draft(id, template).unwrap();
    catalog
        .save_override(
            id,
            template.to_owned(),
            crate::prompt_catalog::warning_acknowledgments(template, &warnings),
        )
        .unwrap();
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
    app.codex_limits_warning = None;
    app.task_recovery_warning = None;
    app.projection_warning = None;
    app.project_warning = None;
    app.project_registry_warning = None;
    app.queue_warning = None;
    app.backlog_warning = None;
    app.interactive_session_warning = None;
    app.crash_warning = None;
    app.worktree_warning = None;
}

fn push_reported_usage_turn(
    record: &mut InteractiveSessionRecord,
    status: InteractiveSessionTurnStatus,
    usd: f64,
    input: u64,
    output: u64,
    cached: u64,
) {
    let index = record.push_pending_turn(None, None);
    let turn = record
        .turns
        .iter_mut()
        .find(|turn| turn.index == index)
        .unwrap();
    turn.status = status;
    turn.request_usage
        .push(crate::artifacts::RequestUsageRecord {
            input_tokens: input,
            output_tokens: output,
            cached_input_tokens: cached,
            reported_turn_usd: serde_json::Number::from_f64(usd),
            ..crate::artifacts::RequestUsageRecord::default()
        });
}

fn chat_border_and_tab_strip(app: &TuiApp, buffer: &Buffer, tab_id: u64) -> (String, String, Rect) {
    let pane = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.tab_id == Some(tab_id))
        .expect("chat pane");
    let border = buffer_row_text(buffer, pane.content.y, pane.content.x, pane.content.width);
    let strip = buffer_row_text(
        buffer,
        pane.tab_strip.y,
        pane.tab_strip.x,
        pane.tab_strip.width,
    );
    (border, strip, pane.content)
}

fn assert_plain_chat_border(buffer: &Buffer, content: Rect, border: &str) {
    let left = buffer[(content.x, content.y)].symbol().to_owned();
    let right = buffer[(content.right() - 1, content.y)].symbol().to_owned();
    let fill = buffer[(content.x + 1, content.y)].symbol().to_owned();
    let expected = format!(
        "{left}{}{right}",
        fill.repeat(usize::from(content.width.saturating_sub(2)))
    );
    assert_eq!(border, expected);
}

fn assert_chat_border_usage(buffer: &Buffer, content: Rect, border: &str, expected_usage: &str) {
    let left = buffer[(content.x, content.y)].symbol().to_owned();
    let right = buffer[(content.right() - 1, content.y)].symbol().to_owned();
    let fill = buffer[(content.x + 1, content.y)].symbol().to_owned();
    let usage_width = UnicodeWidthStr::width(expected_usage);
    let fill_width = usize::from(content.width.saturating_sub(2)).saturating_sub(usage_width);
    let expected = format!("{left}{}{expected_usage}{right}", fill.repeat(fill_width));
    assert_eq!(border, expected);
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

fn build_fake_harness_executable(root: &Utf8Path, name: &str, exit_code: i32) -> PathBuf {
    let source = root.join(format!("{name}_fake.rs"));
    let exe = root.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    fs::write(
        &source,
        format!(
            r#"
fn main() {{
println!("fake-output");
std::process::exit({exit_code});
}}
"#
        ),
    )
    .unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = std::process::Command::new(rustc)
        .arg(source.as_str())
        .arg("-o")
        .arg(exe.as_str())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "rustc failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    exe.into_std_path_buf()
}

fn pump_tui_messages_until_tab_closes(
    app: &mut TuiApp,
    app_rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
    tab_id: u64,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.tabs.iter().any(|tab| tab.id == tab_id) {
        let mut handled_message = false;
        while let Ok(message) = app_rx.try_recv() {
            handled_message = true;
            app.handle_tui_message(message);
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for PTY tab {tab_id} to close"
        );
        if !handled_message {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn build_fake_interactive_recorder(
    root: &Utf8Path,
    name: &str,
    args_path: &Utf8Path,
    input_path: &Utf8Path,
) -> PathBuf {
    let source = root.join(format!("{name}_interactive_recorder.rs"));
    let exe = root.join(format!(
        "{name}-interactive{}",
        std::env::consts::EXE_SUFFIX
    ));
    let args_literal = format!("{:?}", args_path.as_str());
    let input_literal = format!("{:?}", input_path.as_str());
    fs::write(
        &source,
        format!(
            r#"
use std::io::{{self, BufRead, Write}};

fn main() {{
    let args = std::env::args().skip(1).collect::<Vec<_>>().join("\n");
    std::fs::write({args_literal}, args).unwrap();
    println!("ready");
    io::stdout().flush().unwrap();

    let mut input = String::new();
    let _ = io::stdin().lock().read_line(&mut input);
    std::fs::write({input_literal}, input.as_bytes()).unwrap();
}}
"#
        ),
    )
    .unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = std::process::Command::new(rustc)
        .arg(source.as_str())
        .arg("-o")
        .arg(exe.as_str())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "rustc failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    exe.into_std_path_buf()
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

fn append_codex_session_lines(app: &mut TuiApp, tab_id: u64, start: usize, end: usize) {
    let mut chunk = (start..=end)
        .map(|line| format!("codex transcript line {line:02}\n"))
        .collect::<Vec<_>>()
        .join("");
    if chunk.ends_with('\n') {
        chunk.pop();
    }
    if start > 1 {
        chunk.insert(0, '\n');
    }
    app.handle_codex_session_event(tab_id, CodexSessionEvent::Output { chunk });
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

fn codex_session_cache_snapshot(app: &TuiApp, tab_id: u64) -> (CodexSessionRenderCacheKey, u64) {
    let cache = codex_session_tab_ref(app, tab_id)
        .render_cache
        .as_ref()
        .expect("Codex session render cache");
    (cache.key.clone(), cache.rebuild_count)
}

fn append_process_lines(app: &mut TuiApp, tab_id: u64, start: usize, end: usize) {
    let mut text = (start..=end)
        .map(|line| format!("process transcript line {line:02}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    if start > 1 {
        text.insert_str(0, "\r\n");
    }
    let bytes = text.into_bytes();
    let buffer = process_tab_ref(app, tab_id).output_buffer.clone();
    push_shared_output(&buffer, &bytes);
    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(
        TuiSessionOutputTarget::Process { tab_id },
    )));
}

fn process_tab_ref(app: &TuiApp, tab_id: u64) -> &ProcessTab {
    app.tabs
        .iter()
        .find_map(|tab| match &tab.kind {
            MainTabKind::Process(process) if tab.id == tab_id => Some(process.as_ref()),
            _ => None,
        })
        .expect("process tab")
}

fn interactive_session_status(app: &TuiApp, session_id: uuid::Uuid) -> InteractiveSessionStatus {
    app.interactive_sessions
        .iter()
        .find(|record| record.id == session_id)
        .expect("interactive session record")
        .status
}

fn assert_process_tab_killed(app: &TuiApp, tab_id: u64) {
    assert!(
        process_tab_ref(app, tab_id).status.is_killed(),
        "process tab should remain killed"
    );
}

fn success_pty_exit() -> PtyExit {
    PtyExit {
        code: 0,
        signal: None,
        success: true,
    }
}

fn failed_pty_exit(code: u32) -> PtyExit {
    PtyExit {
        code,
        signal: None,
        success: false,
    }
}

fn codex_session_stub(title: &str) -> CodexSessionTab {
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
        semantic_transcript: Vec::new(),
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
        pending_question: None,
        queued_turns: CodexQueuedTurns::new(),
        scroll: 0,
        follow_tail: true,
        pending_fold_reveal: None,
    }
}

fn codex_launch_options(prompt: &str) -> InteractiveLaunchOptions {
    InteractiveLaunchOptions {
        opencode_approval: None,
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

fn attach_codex_session_record_for_tab(
    app: &mut TuiApp,
    tab_id: u64,
    requested_model: &str,
) -> (uuid::Uuid, u32, u64) {
    let (session_id, title, cwd, markdown_log_path, jsonl_log_path, turn_generation) = {
        let session = codex_session_tab_ref(app, tab_id);
        (
            session.session_id,
            session.title.clone(),
            session.cwd.clone(),
            session.markdown_log_path.clone(),
            session.jsonl_log_path.clone(),
            session
                .active_turn_generation
                .expect("active turn generation"),
        )
    };
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        title,
        cwd,
        Some(markdown_log_path),
        vec![jsonl_log_path],
        Vec::new(),
        tab_id,
    );
    record.id = session_id;
    let turn_index = record.push_pending_turn(Some(requested_model.to_owned()), None);
    record.mark_turn_running(Some(turn_index), turn_generation);
    app.add_interactive_session(record).unwrap();
    let index = app.tab_index_by_id(tab_id).expect("Codex tab index");
    let MainTabKind::CodexSession(session) = &mut app.tabs[index].kind else {
        panic!("expected Codex session tab");
    };
    session.active_turn_index = Some(turn_index);
    (session_id, turn_index, turn_generation)
}

fn assert_working_tab_title(title: &str, body: &str, mode: IconMode) {
    let expected = (0..4)
        .map(|frame| {
            format!(
                "{} {body}",
                agent_session_marker_for_frame(mode, AgentSessionState::Working, frame)
            )
        })
        .collect::<Vec<_>>();
    assert!(
        expected.iter().any(|expected| expected == title),
        "expected one of {expected:?}, got {title:?}"
    );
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
        config_trust_warnings: Vec::new(),
        recent_crashes: Vec::new(),
    }
}

pub(super) fn test_app(root: Utf8PathBuf) -> TuiApp {
    let mut app = TuiApp::new(root).unwrap();
    app.refresh_tasks();
    app.refresh_queue_lightweight();
    app.refresh_project_state();
    app.project_warning = None;
    let repository =
        load_repository_index_projection(&app.base_dir, app.git_base_dir(), &app.git_status);
    app.file_mention_candidates = repository.candidates.clone();
    app.explorer
        .replace_repository_index(repository.files.clone());
    app.repository_index_projection.publish_now(repository);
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

async fn validate_restored_chat(app: &mut TuiApp) {
    // A saved layout may already have opened a placeholder. Run the same
    // validation as startup before testing an explicit reopen of the card.
    if app
        .focused_chat()
        .is_some_and(|chat| chat.restoring_history)
    {
        let (history_tx, mut history_rx) = mpsc::unbounded_channel();
        app.runtime_tx = Some(history_tx);
        app.start_restored_histories();
        app.handle_tui_message(receive_tui_message(&mut history_rx).await);
        app.runtime_tx = None;
    }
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

fn assert_passive_error(app: &TuiApp) {
    let message = app.error_message.as_deref().unwrap_or_default();
    assert!(
        message.to_ascii_lowercase().contains("passive tui"),
        "{message}"
    );
}

fn task_metadata_count(root: &Utf8Path) -> usize {
    let tasks_dir = tasks_root(root);
    if !tasks_dir.exists() {
        return 0;
    }
    fs::read_dir(&tasks_dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            Utf8PathBuf::from_path_buf(entry.path())
                .ok()
                .is_some_and(|path| task_metadata_path(&path).exists())
        })
        .count()
}

fn seed_file_mention_candidates(app: &mut TuiApp, paths: &[&str]) {
    app.file_mention_candidates = paths
        .iter()
        .map(|path| FileMentionCandidate {
            path: (*path).to_owned(),
            changed: false,
        })
        .collect();
}

fn assert_open_file_lines(app: &TuiApp, title: &str, expected: &[&str]) {
    let Some(file) = app.tabs.iter().find_map(|tab| match &tab.kind {
        MainTabKind::File(file) if file.title == title => Some(file),
        _ => None,
    }) else {
        panic!("file tab {title} not found");
    };
    let FileContent::Text(lines) = &file.content else {
        panic!("file tab {title} is not text");
    };
    assert_eq!(
        lines.iter().map(String::as_str).collect::<Vec<_>>(),
        expected
    );
}

fn read_active_task_metadata(active: &ActiveTask) -> TaskMetadata {
    read_json(task_metadata_path(active.task_dir.as_ref().unwrap())).unwrap()
}

fn for_each_batch_id(metadata: &TaskMetadata) -> Option<&str> {
    metadata
        .input
        .as_ref()
        .and_then(|input| input.input.as_ref())
        .and_then(|value| value.get("for_each"))
        .and_then(|for_each| for_each.get("batch_id"))
        .and_then(serde_json::Value::as_str)
}

fn for_each_item_text(metadata: &TaskMetadata) -> Option<&str> {
    metadata
        .input
        .as_ref()
        .and_then(|input| input.input.as_ref())
        .and_then(|value| value.get("for_each"))
        .and_then(|for_each| for_each.get("item"))
        .and_then(serde_json::Value::as_str)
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

fn assert_workspace_panes_reference_only(
    node: &Option<WorkspacePaneNode>,
    valid_tab_ids: &BTreeSet<u64>,
) {
    match node {
        Some(WorkspacePaneNode::Leaf { tab_ids, .. }) => {
            assert!(!tab_ids.is_empty());
            assert!(tab_ids.iter().all(|tab_id| valid_tab_ids.contains(tab_id)));
        }
        Some(WorkspacePaneNode::Split { first, second, .. }) => {
            assert_workspace_panes_reference_only(&Some((**first).clone()), valid_tab_ids);
            assert_workspace_panes_reference_only(&Some((**second).clone()), valid_tab_ids);
        }
        None => {}
    }
}

fn seed_modal_dismissal_composer_draft(app: &mut TuiApp, draft: &str) -> Instant {
    app.reconcile_shared_composer();
    app.set_shared_composer_expanded(true);
    app.composer.prompt = draft.to_owned();
    app.composer.cursor = 0;
    app.focus_pane = FocusPane::Main;
    app.composer.focus = ComposerFocus::Mode;
    let stale_caret = Instant::now() - Duration::from_secs(60);
    app.composer.caret_epoch = stale_caret;
    stale_caret
}

fn assert_composer_focus_restored_after_modal_dismissal(
    app: &TuiApp,
    draft: &str,
    stale_caret: Instant,
) {
    assert_eq!(app.composer.prompt, draft);
    assert_eq!(app.focus_pane, FocusPane::Composer);
    assert_eq!(app.composer.focus, ComposerFocus::Prompt);
    assert_eq!(app.composer.cursor, draft.len());
    assert!(app.composer.caret_epoch > stale_caret);
}

fn assert_composer_focus_unchanged_after_modal_action(
    app: &TuiApp,
    draft: &str,
    stale_caret: Instant,
) {
    assert_eq!(app.composer.prompt, draft);
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert_eq!(app.composer.focus, ComposerFocus::Mode);
    assert_eq!(app.composer.cursor, 0);
    assert_eq!(app.composer.caret_epoch, stale_caret);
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

fn active_task_tab_count(app: &TuiApp, task_key: TaskKey) -> usize {
    app.tabs
        .iter()
        .filter(|tab| {
            matches!(
                &tab.kind,
                MainTabKind::ActiveTask(active_tab) if active_tab.task_key == Some(task_key)
            )
        })
        .count()
}

fn seed_live_user_question(
    app: &mut TuiApp,
    task_key: TaskKey,
    task_id: uuid::Uuid,
    answer_tx: mpsc::UnboundedSender<crate::harness_adapters::HarnessLiveAnswer>,
    question: &str,
    options: Vec<UserQuestionOption>,
) {
    seed_live_harness_question(
        app,
        task_key,
        task_id,
        answer_tx,
        HarnessUserQuestion {
            explain: None,
            question: question.to_owned(),
            options,
            kind: HarnessQuestionKind::CodexUpdate,
            restored_indices: Vec::new(),
        },
    );
}

fn seed_live_harness_question(
    app: &mut TuiApp,
    task_key: TaskKey,
    task_id: uuid::Uuid,
    answer_tx: mpsc::UnboundedSender<HarnessLiveAnswer>,
    question: HarnessUserQuestion,
) {
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.live_answer_sender = Some(answer_tx);
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::UserQuestion {
                step_id: "plan".to_owned(),
                batch: question.into(),
            },
        ),
    }));
    show_dashboard_for_modal(app);
}

pub(super) fn clear_startup_tab(app: &mut TuiApp) {
    if matches!(
        active_tab_kind(app),
        Some(MainTabKind::Core(MainView::Dashboard))
    ) {
        app.close_active_tab();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordingBackendCall {
    Draw,
    HideCursor,
    ShowCursor,
    SetCursorPosition(u16, u16),
    Flush,
}

struct RecordingBackend {
    inner: TestBackend,
    calls: Vec<RecordingBackendCall>,
    fail_next: Option<RecordingBackendCall>,
}

impl RecordingBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            inner: TestBackend::new(width, height),
            calls: Vec::new(),
            fail_next: None,
        }
    }

    fn calls(&self) -> &[RecordingBackendCall] {
        &self.calls
    }

    fn clear_calls(&mut self) {
        self.calls.clear();
    }

    fn record(&mut self, call: RecordingBackendCall) -> io::Result<()> {
        self.calls.push(call);
        if self.fail_next == Some(call) {
            self.fail_next = None;
            return Err(io::Error::from_raw_os_error(1450));
        }
        Ok(())
    }
}

impl Backend for RecordingBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::result::Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.record(RecordingBackendCall::Draw)?;
        self.inner.draw(content).map_err(io::Error::other)
    }

    fn hide_cursor(&mut self) -> std::result::Result<(), Self::Error> {
        self.record(RecordingBackendCall::HideCursor)?;
        self.inner.hide_cursor().map_err(io::Error::other)
    }

    fn show_cursor(&mut self) -> std::result::Result<(), Self::Error> {
        self.record(RecordingBackendCall::ShowCursor)?;
        self.inner.show_cursor().map_err(io::Error::other)
    }

    fn get_cursor_position(&mut self) -> std::result::Result<Position, Self::Error> {
        self.inner.get_cursor_position().map_err(io::Error::other)
    }

    fn set_cursor_position<P: Into<Position>>(
        &mut self,
        position: P,
    ) -> std::result::Result<(), Self::Error> {
        let position = position.into();
        self.record(RecordingBackendCall::SetCursorPosition(
            position.x, position.y,
        ))?;
        self.inner
            .set_cursor_position(position)
            .map_err(io::Error::other)
    }

    fn clear(&mut self) -> std::result::Result<(), Self::Error> {
        self.inner.clear().map_err(io::Error::other)
    }

    fn clear_region(&mut self, clear_type: ClearType) -> std::result::Result<(), Self::Error> {
        self.inner
            .clear_region(clear_type)
            .map_err(io::Error::other)
    }

    fn size(&self) -> std::result::Result<Size, Self::Error> {
        self.inner.size().map_err(io::Error::other)
    }

    fn window_size(&mut self) -> std::result::Result<WindowSize, Self::Error> {
        self.inner.window_size().map_err(io::Error::other)
    }

    fn flush(&mut self) -> std::result::Result<(), Self::Error> {
        self.record(RecordingBackendCall::Flush)?;
        self.inner.flush().map_err(io::Error::other)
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

fn semantic_transcript_fixture_styles(buffer: &Buffer) -> Vec<(Color, Modifier)> {
    let style = |line: &str, fragment: &str| buffer_fragment_style(buffer, line, fragment);
    let marker = |line: &str| {
        let (x, y) = buffer_fragment_position(buffer, line, "$");
        let cell = &buffer[(x.saturating_sub(2), y)];
        (cell.fg, cell.modifier)
    };
    vec![
        style("$ styleprobe --warning normal-argument", "$"),
        style("$ styleprobe --warning normal-argument", "styleprobe"),
        style("$ styleprobe --warning normal-argument", "--warning"),
        style("$ styleprobe --warning normal-argument", "normal-argument"),
        marker("$ styleprobe --warning normal-argument"),
        marker("$ successprobe success-argument"),
        marker("$ failureprobe failure-argument"),
        style("3 commands", "3 commands"),
        style("1 failed", "1 failed"),
        style("\\ ", "\\"),
    ]
}

fn semantic_markdown_fixture_styles(buffer: &Buffer) -> Vec<(Color, Modifier)> {
    vec![
        buffer_fragment_style(buffer, "Semantic heading", "Semantic"),
        buffer_fragment_style(buffer, "Rendered bold text with inline code.", "bold text"),
        buffer_fragment_style(buffer, "fn semantic_probe() -> bool { true }", "fn"),
    ]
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

fn find_buffer_row_containing(buffer: &Buffer, area: Rect, needle: &str) -> Option<u16> {
    (area.y..area.y.saturating_add(area.height))
        .find(|row| buffer_row_text(buffer, *row, area.x, area.width).contains(needle))
}

fn buffer_area_text(buffer: &Buffer, area: Rect) -> String {
    (area.y..area.y.saturating_add(area.height))
        .map(|row| buffer_row_text(buffer, row, area.x, area.width))
        .collect::<Vec<_>>()
        .join("\n")
}

fn table_column_values(
    buffer: &Buffer,
    dialog: Rect,
    headers: [&str; 4],
    column: usize,
) -> Vec<String> {
    let row_chars = |y: u16| {
        buffer_row_text(buffer, y, dialog.x, dialog.width)
            .chars()
            .collect::<Vec<char>>()
    };
    let header_line = row_chars(dialog.y.saturating_add(1));
    let starts = headers
        .iter()
        .map(|label| {
            let needle = label.chars().collect::<Vec<char>>();
            header_line
                .windows(needle.len())
                .position(|window| window == needle.as_slice())
                .unwrap_or_else(|| panic!("header {label:?} not found"))
        })
        .collect::<Vec<_>>();
    let start = starts[column];
    let end = starts
        .get(column + 1)
        .copied()
        .unwrap_or_else(|| header_line.len().saturating_sub(1));
    let mut values: Vec<String> = Vec::new();
    let bottom = dialog.y.saturating_add(dialog.height).saturating_sub(1);
    for y in dialog.y.saturating_add(2)..bottom {
        let chars = row_chars(y);
        let before = chars[1..start.min(chars.len())].iter().collect::<String>();
        let cell = chars[start.min(chars.len())..end.min(chars.len())]
            .iter()
            .collect::<String>();
        let cell = cell.trim();
        if before.trim().is_empty() {
            if !cell.is_empty() {
                if let Some(last) = values.last_mut() {
                    last.push_str(cell);
                } else {
                    values.push(cell.to_owned());
                }
            }
        } else {
            values.push(cell.to_owned());
        }
    }
    values
}

fn assert_card_text_omits_favorite_label(buffer: &Buffer, card: &MainContentHit) {
    let text = buffer_area_text(buffer, card.area);
    assert!(!text.contains("fav"), "{text}");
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

fn activity_rail_item_is_active(app: &TuiApp, buffer: &Buffer, item: ActivityRailItem) -> bool {
    let rail = app.layout.activity_rail.expect("activity rail");
    let y = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == item)
        .expect("activity rail hit")
        .y;
    let indicator = &buffer[(rail.x, y)];
    let icon = &buffer[(rail.x + 1, y)];
    if indicator.symbol() == " " {
        assert_eq!(icon.fg, app.palette.muted);
        return false;
    }
    let marker = match app.icon_mode {
        IconMode::Ascii => "|",
        _ => "▎",
    };
    assert_eq!(indicator.symbol(), marker);
    assert_eq!(indicator.fg, app.palette.accent);
    assert_eq!(icon.fg, app.palette.accent);
    true
}

fn click_activity_rail_item(app: &mut TuiApp, item: ActivityRailItem) {
    render_to_text(app, 100, 20);
    let rail_x = app
        .layout
        .activity_rail
        .expect("activity rail")
        .x
        .saturating_add(1);
    let y = app
        .layout
        .activity_rail_hits
        .iter()
        .find(|hit| hit.item == item)
        .expect("activity rail hit")
        .y;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), rail_x, y));
}

fn confirmation_button_hit(app: &TuiApp, button: ConfirmationButton) -> ConfirmationButtonHit {
    app.layout
        .confirmation_button_hits
        .iter()
        .find(|hit| hit.button == button)
        .copied()
        .expect("confirmation button hit")
}

fn step_failure_button_hit(
    app: &TuiApp,
    button: StepFailureDialogButton,
) -> StepFailureDialogButtonHit {
    app.layout
        .step_failure_button_hits
        .iter()
        .find(|hit| hit.button == button)
        .copied()
        .expect("step failure button hit")
}

fn completion_result_button_hit(
    app: &TuiApp,
    button: CompletionResultDialogButton,
) -> CompletionResultDialogButtonHit {
    app.layout
        .completion_result_button_hits
        .iter()
        .find(|hit| hit.button == button)
        .copied()
        .expect("completion result button hit")
}

fn feature_suggestion_add_hit(app: &TuiApp, index: usize) -> FeatureSuggestionAddHit {
    app.layout
        .feature_suggestion_add_hits
        .iter()
        .find(|hit| hit.index == index)
        .copied()
        .expect("feature suggestion add hit")
}

fn audit_finding_action_hit(
    app: &TuiApp,
    index: usize,
    action: AuditFindingAction,
) -> AuditFindingActionHit {
    app.layout
        .audit_finding_action_hits
        .iter()
        .find(|hit| hit.index == index && hit.action == action)
        .copied()
        .expect("audit finding action hit")
}

fn audit_finding_item(
    title: &str,
    severity: &str,
    affected_module: &str,
    fix_prompt: &str,
) -> AuditFindingDialogItem {
    AuditFindingDialogItem {
        finding: AuditCodebaseFinding {
            title: title.to_owned(),
            severity: severity.parse().expect("valid test finding severity"),
            confidence: AuditConfidence::High,
            module: affected_module.to_owned(),
            category: "reliability".to_owned(),
            evidence: "Finding evidence".to_owned(),
            location: FindingLocation {
                path: "src/queue.rs".to_owned(),
                line_start: 1,
                line_end: 1,
            },
            impact: "User-visible failure".to_owned(),
            recommendation: "Apply the recommended fix.".to_owned(),
            fix_prompt: fix_prompt.to_owned(),
        },
        created: None,
    }
}

fn audit_finding_json(
    title: &str,
    severity: &str,
    affected_module: &str,
    fix_prompt: &str,
) -> serde_json::Value {
    json!({
        "title": title,
        "severity": severity,
        "confidence": "high",
        "module": affected_module,
        "category": "reliability",
        "evidence": "Finding evidence",
        "location": {
            "path": "src/queue.rs",
            "line_start": 1,
            "line_end": 1,
        },
        "impact": "User-visible failure",
        "recommendation": "Apply the recommended fix.",
        "fix_prompt": fix_prompt,
    })
}

fn feature_suggestion_item(
    title: &str,
    reason: &str,
    importance: i32,
    popularity_signal: &str,
) -> FeatureSuggestionDialogItem {
    FeatureSuggestionDialogItem {
        suggestion: FeatureSuggestion {
            title: title.to_owned(),
            rationale: reason.to_owned(),
            score: u32::try_from(importance)
                .expect("positive test feature score")
                .clamp(1, 100),
            evidence: vec![FeatureEvidence {
                kind: ResearchEvidenceKind::LocalInference,
                summary: popularity_signal.to_owned(),
                url: None,
            }],
        },
        added: false,
    }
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

fn composer_workflow_field_hits(
    app: &TuiApp,
    field: ComposerWorkflowField,
) -> Vec<ComposerWorkflowFieldHit> {
    app.layout
        .composer_workflow_field_hits
        .iter()
        .filter(|hit| hit.field == field)
        .cloned()
        .collect()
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

fn composer_workflow_title_hit(app: &TuiApp, step_id: &str) -> ComposerWorkflowTitleHit {
    app.layout
        .composer_workflow_title_hits
        .iter()
        .find(|hit| hit.step_id == step_id)
        .cloned()
        .expect("composer workflow title hit")
}

fn rendered_composer_prompt_area(app: &TuiApp) -> Rect {
    app.layout.composer_prompt.expect("composer prompt layout")
}

fn composer_prompt_text_position(buffer: &Buffer, app: &TuiApp, needle: &str) -> (u16, u16) {
    let prompt_area = rendered_composer_prompt_area(app);
    let prompt_x = prompt_area
        .x
        .saturating_add(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    let prompt_width = prompt_area
        .width
        .saturating_sub(COMPOSER_PROMPT_PREFIX_WIDTH as u16);
    for row in prompt_area.y..prompt_area.y.saturating_add(prompt_area.height) {
        let text = buffer_row_text(buffer, row, prompt_x, prompt_width);
        if let Some(offset) = text.find(needle) {
            return (prompt_x.saturating_add(offset as u16), row);
        }
    }
    panic!("composer prompt text not found: {needle:?}");
}

fn open_slash_completion_for_test(app: &mut TuiApp, prompt: &str, selected: usize) {
    app.composer.prompt = prompt.to_owned();
    app.composer.cursor = app.composer.prompt.len();
    app.composer.slash_completion = slash_command_completion(prompt, selected, &app.workflows);
}

fn active_tab_kind(app: &TuiApp) -> Option<&MainTabKind> {
    app.tabs.get(app.active_tab).map(|tab| &tab.kind)
}

fn active_tab_kind_mut(app: &mut TuiApp) -> Option<&mut MainTabKind> {
    app.tabs.get_mut(app.active_tab).map(|tab| &mut tab.kind)
}

fn dashboard_tab_count(app: &TuiApp) -> usize {
    app.tabs
        .iter()
        .filter(|tab| matches!(tab.kind, MainTabKind::Core(MainView::Dashboard)))
        .count()
}

fn file_tab_scroll(app: &TuiApp, path: &Utf8Path) -> Option<usize> {
    app.tabs.iter().find_map(|tab| match &tab.kind {
        MainTabKind::File(file) if file.path == path => Some(file.scroll),
        _ => None,
    })
}

fn active_task_tab_scroll(app: &TuiApp) -> Option<usize> {
    match active_tab_kind(app)? {
        MainTabKind::Task(tab) => Some(tab.output.transcript_scroll),
        MainTabKind::ActiveTask(tab) => Some(tab.output.transcript_scroll),
        _ => None,
    }
}

fn active_task_output_scroll(app: &TuiApp) -> Option<usize> {
    match active_tab_kind(app)? {
        MainTabKind::Task(tab) => Some(tab.output.content_scroll),
        MainTabKind::ActiveTask(tab) => Some(tab.output.content_scroll),
        _ => None,
    }
}

fn active_task_semantic_cache_snapshot(
    app: &TuiApp,
    task_key: TaskKey,
) -> (LiveSemanticTranscriptRenderCacheKey, u64) {
    let cache = app
        .active_tasks
        .get(&task_key)
        .and_then(|active| active.semantic_transcript.render_cache())
        .expect("active semantic transcript cache");
    (cache.key.clone(), cache.rebuild_count)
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

fn active_task_tab_follow_tail(app: &TuiApp) -> Option<bool> {
    match active_tab_kind(app)? {
        MainTabKind::ActiveTask(tab) => Some(tab.follow_tail),
        _ => None,
    }
}

fn file_tab_view_mode(app: &TuiApp, path: &Utf8Path) -> Option<FileViewMode> {
    app.tabs.iter().find_map(|tab| match &tab.kind {
        MainTabKind::File(file) if file.path == path => Some(file.view_mode),
        _ => None,
    })
}

fn file_tab_markdown_cache_info(app: &TuiApp, path: &Utf8Path) -> Option<(usize, usize)> {
    app.tabs.iter().find_map(|tab| match &tab.kind {
        MainTabKind::File(file) if file.path == path => {
            file.markdown_preview_cache.as_ref().map(|cache| {
                (
                    cache.key.max_width.unwrap_or(0),
                    cache.preview.text.lines.len(),
                )
            })
        }
        _ => None,
    })
}

fn set_file_tab_scroll(app: &mut TuiApp, path: &Utf8Path, scroll: usize) {
    if let Some(file) = app.tabs.iter_mut().find_map(|tab| match &mut tab.kind {
        MainTabKind::File(file) if file.path == path => Some(file),
        _ => None,
    }) {
        file.scroll = scroll;
    }
}

fn save_workspace_tabs(root: &Utf8Path, tabs: Vec<WorkspaceTabState>, active_tab_id: u64) {
    let tab_ids = tabs.iter().map(|tab| tab.id).collect::<Vec<_>>();
    save_tui_state(
        root,
        TuiState {
            focus_pane: Some("main".to_owned()),
            active_pane_id: Some(7),
            active_tab_id: Some(active_tab_id),
            tabs,
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 7,
                tab_ids,
                active: 0,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();
}

fn workspace_worktree_diff_tab(
    id: u64,
    path: &str,
    old_path: Option<&str>,
    status: &str,
) -> WorkspaceTabState {
    WorkspaceTabState {
        id,
        kind: WorkspaceTabKindState::GitDiff {
            target: WorkspaceGitDiffTargetState::Worktree {
                path: path.to_owned(),
                old_path: old_path.map(str::to_owned),
                status: status.to_owned(),
            },
            layout_mode: "auto".to_owned(),
            collapse_unchanged: true,
            cursor_anchor: None,
            viewport_anchor: None,
        },
    }
}

fn workspace_commit_diff_tab(
    id: u64,
    commit: &str,
    parent: Option<&str>,
    path: &str,
    old_path: Option<&str>,
    status: &str,
) -> WorkspaceTabState {
    WorkspaceTabState {
        id,
        kind: WorkspaceTabKindState::GitDiff {
            target: WorkspaceGitDiffTargetState::CommitFile {
                commit: commit.to_owned(),
                short_commit: short_git_sha(commit),
                parent: parent.map(str::to_owned),
                parent_short: parent.map(short_git_sha),
                path: path.to_owned(),
                old_path: old_path.map(str::to_owned),
                status: status.to_owned(),
            },
            layout_mode: "auto".to_owned(),
            collapse_unchanged: true,
            cursor_anchor: None,
            viewport_anchor: None,
        },
    }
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

fn active_git_diff_scroll(app: &TuiApp) -> Option<usize> {
    match active_tab_kind(app) {
        Some(MainTabKind::GitDiff(diff)) => Some(diff.scroll),
        _ => None,
    }
}

fn active_git_diff_cursor(app: &TuiApp) -> Option<usize> {
    match active_tab_kind(app) {
        Some(MainTabKind::GitDiff(diff)) => Some(diff.cursor),
        _ => None,
    }
}

fn active_git_diff_hunk_index(app: &TuiApp) -> Option<usize> {
    match active_tab_kind(app) {
        Some(MainTabKind::GitDiff(diff)) => diff.hunk_index,
        _ => None,
    }
}

fn set_active_git_diff_scroll(app: &mut TuiApp, scroll: usize) {
    if let Some(MainTabKind::GitDiff(diff)) =
        app.tabs.get_mut(app.active_tab).map(|tab| &mut tab.kind)
    {
        diff.scroll = scroll;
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

fn git_diff_tab_titles(app: &TuiApp) -> Vec<String> {
    app.tabs
        .iter()
        .filter_map(|tab| match &tab.kind {
            MainTabKind::GitDiff(diff) => Some(diff.title.clone()),
            _ => None,
        })
        .collect()
}

fn git_row_index(app: &TuiApp, matches: impl Fn(&GitPanelRow) -> bool) -> usize {
    git_panel_rows(&app.git_status)
        .iter()
        .position(matches)
        .expect("git row")
}

fn cached_git_paths(root: &Utf8Path) -> Vec<String> {
    let bytes =
        crate::git::run_git_bytes_at(root, ["diff", "--cached", "--name-only", "-z"]).unwrap();
    crate::git::parse_nul_terminated_paths(&bytes)
}

fn git_branch_action_hit(app: &mut TuiApp, action: GitPanelAction) -> GitActionHit {
    render_to_text(app, 100, 20);
    let hit = *app
        .layout
        .git_action_hits
        .iter()
        .find(|hit| hit.action == GitPanelAction::CommitMenu)
        .unwrap();
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.x_start,
        hit.y,
    ));
    render_to_text(app, 100, 20);
    let (rect, _) = app
        .git_view
        .menu
        .as_ref()
        .unwrap()
        .hits
        .iter()
        .find(|(_, a)| *a == action)
        .unwrap();
    GitActionHit {
        action,
        x_start: rect.x,
        x_end: rect.right() - 1,
        y: rect.y,
        row_index: 0,
    }
}

fn diff_content_areas(app: &TuiApp) -> (Rect, Rect) {
    let outer = app
        .layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == app.active_pane_id)
        .unwrap()
        .content;
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(outer);
    let content = vertical[1];
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(content);
    let block = ratatui::widgets::Block::bordered();
    (block.inner(panes[0]), block.inner(panes[1]))
}

fn pane_tab_strip(app: &TuiApp, pane_id: u64) -> Rect {
    app.layout
        .pane_hits
        .iter()
        .find(|pane| pane.id == pane_id)
        .map(|pane| pane.tab_strip)
        .unwrap()
}

fn numbered_lines(prefix: &str, count: usize) -> String {
    (0..count)
        .map(|index| format!("{prefix}-{index}\n"))
        .collect::<String>()
}

fn ctrl_key(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn shift_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

fn tiny_clipboard_image() -> ClipboardImage {
    ClipboardImage {
        width: 2,
        height: 1,
        bytes: vec![255, 0, 0, 255, 0, 255, 0, 255],
    }
}

fn decode_windows_vt_input(input: &str, fragmented: bool) -> Vec<Event> {
    let mut converter = WindowsVtInputConverter::new();
    if !fragmented {
        return converter.parse_bytes(input.as_bytes(), false);
    }
    let mut events = Vec::new();
    for byte in input.as_bytes() {
        events.extend(converter.parse_bytes(std::slice::from_ref(byte), true));
    }
    events.extend(converter.flush());
    events
}

fn composer_png_attachment(
    name: &str,
    width: u32,
    height: u32,
    size_bytes: u64,
) -> ComposerImageAttachment {
    ComposerImageAttachment {
        name: name.to_owned(),
        width,
        height,
        size_bytes,
        png_bytes: vec![137, 80, 78, 71],
    }
}

fn alt_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn composer_selection_bounds(app: &TuiApp) -> Option<(usize, usize)> {
    let selection = app.composer.selection?;
    let (start, end) = if selection.anchor <= selection.focus {
        (selection.anchor, selection.focus)
    } else {
        (selection.focus, selection.anchor)
    };
    (start < end).then_some((start, end))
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

fn task_output_action_hit(app: &TuiApp, action: TaskOutputAction) -> TaskOutputActionHit {
    app.layout
        .task_output_action_hits
        .iter()
        .find(|hit| hit.action == action)
        .copied()
        .expect("task output action hit")
}

fn settings_cell_hit(
    app: &TuiApp,
    expected_row: usize,
    expected_column: SettingsColumn,
) -> MainContentHit {
    main_hit(app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsCell { role_index, column }
                if *role_index == expected_row && *column == expected_column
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

fn text_position_in_area(buffer: &Buffer, area: Rect, text: &str) -> Option<(u16, u16)> {
    (area.y..area.y.saturating_add(area.height)).find_map(|y| {
        text_position_in_row(buffer, text, y)
            .filter(|(x, _)| *x >= area.x && *x < area.x.saturating_add(area.width))
    })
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

fn assert_approval_body_starts_inside_margin(buffer: &Buffer, app: &TuiApp) {
    let body = app
        .layout
        .approval_body_hit
        .as_ref()
        .expect("approval body hit");
    let body_row = body.dialog_area.y.saturating_add(2);
    let expected_x = body.dialog_area.x.saturating_add(2);
    let first_text_x = (body.dialog_area.x.saturating_add(1)
        ..body
            .dialog_area
            .x
            .saturating_add(body.dialog_area.width)
            .saturating_sub(1))
        .find(|column| buffer[(*column, body_row)].symbol() != " ")
        .expect("approval body row text");
    assert_eq!(
        first_text_x, expected_x,
        "approval body text should start one cell inside the dialog border"
    );
}

fn assert_dialog_text_box_bg(buffer: &Buffer, x: u16, y: u16, width: u16, bg: Color) {
    for row in y..y.saturating_add(3) {
        for column in x..x.saturating_add(width) {
            assert_eq!(
                buffer[(column, row)].bg,
                bg,
                "expected dialog text box background at ({column}, {row})"
            );
        }
    }
}

fn assert_blank_row_above_reject_feedback(
    buffer: &Buffer,
    label_position: (u16, u16),
    dialog_area: Rect,
) {
    assert!(
        label_position.1 > dialog_area.y.saturating_add(1),
        "Reject feedback label should have room for a blank row above it"
    );
    let blank_row_y = label_position.1.saturating_sub(1);
    let row_text = buffer_row_text(
        buffer,
        blank_row_y,
        dialog_area.x.saturating_add(1),
        dialog_area.width.saturating_sub(2),
    );
    assert!(
        row_text.trim().is_empty(),
        "expected blank row above Reject feedback, got {row_text:?}"
    );
}

fn assert_approval_dialog_bottom_border_follows_margin(
    buffer: &Buffer,
    title_position: (u16, u16),
    content_row: u16,
) {
    let left_border_x = title_position.0.saturating_sub(1);
    let bottom_row = content_row.saturating_add(2);
    assert_eq!(
        buffer[(left_border_x, bottom_row)].symbol(),
        "└",
        "approval dialog should keep exactly one bottom margin below rendered content"
    );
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

fn update_task_delivery_queue_item_status(
    root: &Utf8Path,
    item_id: uuid::Uuid,
    status: QueueItemStatus,
) -> QueueItem {
    let store = QueueStore::new(root.to_path_buf());
    let mut item = store.read_item(item_id).unwrap();
    item.status = status;
    item.phase = task_delivery_queue_phase_for_status(status);
    item.updated_at = OffsetDateTime::now_utc();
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

fn write_blocked_queue_item(root: &Utf8Path) -> QueueItem {
    let store = QueueStore::new(root.to_path_buf());
    let mut item = test_queue_item("sync");
    item.kind = QueueItemKind::RemoteSync {
        reason: "before apply".to_owned(),
        allow_dirty: false,
    };
    item.status = QueueItemStatus::Conflict;
    item.phase = QueuePhase::Rebase;
    item.error = Some("remote rebase conflicted".to_owned());
    store.write_item(&item).unwrap();
    item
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

fn relative_onboarding_test_command(root: &Utf8Path, name: &str, pass: bool) -> Vec<String> {
    if cfg!(windows) {
        let file_name = format!("{name}.cmd");
        let body = if pass {
            "@echo off\r\necho onboarding check passed\r\nexit /b 0\r\n"
        } else {
            "@echo off\r\necho onboarding check failed\r\nexit /b 1\r\n"
        };
        fs::write(root.join(&file_name), body).unwrap();
        vec!["cmd".to_owned(), "/C".to_owned(), file_name]
    } else {
        let file_name = format!("{name}.sh");
        let body = if pass {
            "echo \"onboarding check passed\"\nexit 0\n"
        } else {
            "echo \"onboarding check failed\"\nexit 1\n"
        };
        fs::write(root.join(&file_name), body).unwrap();
        vec!["sh".to_owned(), file_name]
    }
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

fn write_test_skill(root: &Utf8Path, name: &str) {
    let skill_dir = root.join(".agents/skills").join(name);
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(skill_dir.join("SKILL.md"), "test skill\n").unwrap();
}

fn temp_root() -> (TempDir, Utf8PathBuf) {
    temp_utf8_dir()
}

static TUI_GIT_ROOT_TEMPLATE: OnceLock<TempDir> = OnceLock::new();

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

fn write_pool_slot(
    root: &Utf8Path,
    slot_id: &str,
    owner_task_id: Option<uuid::Uuid>,
    lease_task_id: Option<uuid::Uuid>,
) {
    let pool = worktree_pool_root(root);
    fs::create_dir_all(pool.join(slot_id)).unwrap();
    let owner = owner_task_id.map(|task_id| {
        serde_json::json!({
            "task_id": task_id,
            "step_id": "implement"
        })
    });
    fs::write(
        pool.join(format!("{slot_id}.json")),
        serde_json::json!({
            "id": slot_id,
            "owner": owner,
        })
        .to_string(),
    )
    .unwrap();
    if let Some(task_id) = lease_task_id {
        fs::write(
            pool.join(format!("{slot_id}.lease")),
            serde_json::json!({
                "task_id": task_id,
                "step_id": "implement"
            })
            .to_string(),
        )
        .unwrap();
    }
}

pub(super) fn temp_git_root() -> (TempDir, Utf8PathBuf) {
    let template = TUI_GIT_ROOT_TEMPLATE.get_or_init(|| {
        let (temp, root) = temp_root();
        init_git_repo(&root);
        fs::write(root.join("tracked.txt"), "base\n").unwrap();
        fs::write(root.join("empty_index.txt"), "old\n").unwrap();
        fs::write(root.join("delete_me.txt"), "delete\n").unwrap();
        fs::write(root.join("rename_old.txt"), "rename\n").unwrap();
        commit_all(&root, "initial");
        temp
    });
    copy_git_template(Utf8Path::from_path(template.path()).expect("TUI git template path is UTF-8"))
}

fn writable_chat_root(harness: InteractiveHarness) -> (TempDir, Utf8PathBuf) {
    let (temp, root) = temp_git_root();
    if harness == InteractiveHarness::OpenCode {
        crate::opencode_trust::trust_opencode_repository_only(&root).unwrap();
    } else if harness == InteractiveHarness::Claude {
        use crate::claude_trust::{Action, Scope, update};
        update(&root, Action::Grant, Some(Scope::Repository)).unwrap();
    } else if harness == InteractiveHarness::Copilot {
        crate::copilot_trust::update(&root, false, false, false).unwrap();
    } else if harness == InteractiveHarness::Muse {
        use crate::muse_trust::{Action, Scope, update};
        update(&root, Action::Grant, Some(Scope::Chat)).unwrap();
        update(&root, Action::Grant, Some(Scope::UnsandboxedShell)).unwrap();
    }
    (temp, root)
}

fn current_git_branch(root: &Utf8Path) -> String {
    crate::git::run_git_at(root, ["branch", "--show-current"])
        .unwrap()
        .trim()
        .to_owned()
}

fn update_origin_tracking_ref_to_head(root: &Utf8Path) -> String {
    let branch = current_git_branch(root);
    let remote_ref = format!("refs/remotes/origin/{branch}");
    crate::git::run_git_status_at(root, ["update-ref", remote_ref.as_str(), "HEAD"]).unwrap();
    branch
}

fn configure_origin_upstream(root: &Utf8Path, branch: &str) {
    if !crate::git::run_git_raw_at(root, ["remote", "get-url", "origin"])
        .unwrap()
        .success
    {
        crate::git::run_git_status_at(
            root,
            [
                "remote",
                "add",
                "origin",
                "https://example.invalid/forgra.git",
            ],
        )
        .unwrap();
    }
    let branch_remote_key = format!("branch.{branch}.remote");
    let branch_merge_key = format!("branch.{branch}.merge");
    let branch_merge_ref = format!("refs/heads/{branch}");
    crate::git::run_git_status_at(root, ["config", branch_remote_key.as_str(), "origin"]).unwrap();
    crate::git::run_git_status_at(
        root,
        [
            "config",
            branch_merge_key.as_str(),
            branch_merge_ref.as_str(),
        ],
    )
    .unwrap();
}

fn test_channels() -> (
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    let (app_tx, _) = mpsc::unbounded_channel();
    let (log_tx, _) = mpsc::unbounded_channel();
    (app_tx, log_tx)
}

const REVIEW_FULL_CONFIG: &str = r#"{
    "roles":{"review_high":"audit"},
    "harness_profiles":{"audit":{"harness":"antigravity","approval_policy":"full_access"}}
}"#;

fn completed_plan_record(
    root: &Utf8Path,
    log: &Utf8Path,
    harness: InteractiveHarness,
    launch: &InteractiveLaunchOptions,
) -> InteractiveSessionRecord {
    let mut record = InteractiveSessionRecord::new(
        harness,
        "Plan".into(),
        root.to_owned(),
        Some(log.to_owned()),
        vec![],
        vec![],
        1,
    );
    let index = record.push_pending_turn(None, None);
    record.mark_turn_running(Some(index), 1);
    record.mark_turn_terminal(Some(index), InteractiveSessionTurnStatus::Completed);
    record.turns[0].acp_launch = Some(launch.clone());
    record
}

fn finish_diff_loads(app: &mut TuiApp) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while app.loading_diffs() {
        assert!(Instant::now() < deadline);
        app.service_diffs();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn open_test_seeded_plan(
    root: Utf8PathBuf,
    harness: InteractiveHarness,
    plan_turns: u32,
) -> (
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    u64,
    uuid::Uuid,
) {
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(harness, InteractivePreset::Plan, 0);
    let id = app.active_pane_tab_id().unwrap();
    let session_id = app.codex_session_tab_ref_by_id(id).unwrap().session_id;
    let mut record = InteractiveSessionRecord::new(
        harness,
        "Plan".into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        id,
    );
    record.id = session_id;
    for _ in 0..plan_turns {
        let index = record.push_running_turn(None, None);
        let mut launch = codex_launch_options("Plan this");
        launch.preset = InteractivePreset::Plan;
        record.turns.last_mut().unwrap().acp_launch = Some(launch);
        record.mark_turn_terminal(Some(index), InteractiveSessionTurnStatus::Completed);
    }
    record.mark_terminal(InteractiveSessionStatus::Completed);
    app.add_interactive_session(record).unwrap();
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.is_draft = false;
    tab.active_turn_generation = None;
    tab.status = CodexSessionStatus::Idle;
    tab.proposal = Some(super::shell::PlanProposal::new(
        tab.turn_generation,
        "Plan body".into(),
    ));
    let entry = app.palette_entries("Review Proposed Plan").remove(0);
    app.execute_palette_entry(entry, &tx);
    let _ = render_to_text(&mut app, 110, 32);
    (app, tx, logs, id, session_id)
}

fn open_test_standalone_plan(
    root: Utf8PathBuf,
) -> (
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    u64,
) {
    open_test_plan_for(root, InteractiveHarness::Codex)
}

fn open_test_plan_for(
    root: Utf8PathBuf,
    harness: InteractiveHarness,
) -> (
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    u64,
) {
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    app.captured_chat_launches = Some(Vec::new());
    app.open_chat_draft(harness, InteractivePreset::Plan, 0);
    let id = app.active_pane_tab_id().unwrap();
    let session_id = app.codex_session_tab_ref_by_id(id).unwrap().session_id;
    let mut record = InteractiveSessionRecord::new(
        harness,
        "Plan".into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        id,
    );
    record.id = session_id;
    app.interactive_sessions.push(record);
    let tab = app.codex_session_tab_mut_by_id(id).unwrap();
    tab.is_draft = false;
    tab.proposal = Some(super::shell::PlanProposal::new(
        tab.turn_generation,
        "Plan body".into(),
    ));
    let entry = app.palette_entries("Review Proposed Plan").remove(0);
    app.execute_palette_entry(entry, &tx);
    let _ = render_to_text(&mut app, 110, 32);
    (app, tx, logs, id)
}

fn plan_number_key(app: &mut TuiApp, tx: &mpsc::UnboundedSender<TuiMessage>, digit: char) {
    app.handle_key(
        KeyEvent::new(KeyCode::Char(digit), KeyModifiers::NONE),
        tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
}

fn open_test_ask_plan_for_background_clear(
    root: Utf8PathBuf,
) -> (
    TuiApp,
    mpsc::UnboundedSender<TuiMessage>,
    mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    u64,
) {
    let (mut app, tx, logs, origin) = open_test_standalone_plan(root);
    app.codex_session_tab_mut_by_id(origin).unwrap().ask = Some(super::AskKey {
        task: uuid::Uuid::new_v4(),
        sequence: 0,
    });
    (app, tx, logs, origin)
}

#[track_caller]
fn assert_no_interactive_difficulty_labels(text: &str) {
    for label in ["Implement 4–6", "Review 7–8"] {
        assert!(!text.contains(label), "{text}");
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

fn profile_header_hit(
    app: &TuiApp,
    step_id: &str,
    action: ComposerWorkflowProfileAction,
) -> ComposerWorkflowProfileHit {
    app.layout
        .composer_workflow_profile_hits
        .iter()
        .find(|hit| hit.step_id == step_id && hit.action == action)
        .cloned()
        .expect("composer profile header hit")
}

fn open_dialog_from_header(app: &mut TuiApp, step_id: &str) {
    render_to_text(app, 260, 32);
    let hit = app
        .layout
        .composer_workflow_profile_hits
        .iter()
        .find(|hit| {
            hit.step_id == step_id && hit.action == ComposerWorkflowProfileAction::OpenProfiles
        })
        .cloned();
    if let Some(hit) = hit {
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ));
    } else {
        title_menu_action(app, step_id, "View profiles");
    }
    assert!(matches!(
        app.composer.popover,
        Some(ComposerPopover::WorkflowProfiles {
            step_id: ref dialog_step,
            ..
        }) if dialog_step == step_id
    ));
    render_to_text(app, 260, 32);
}

fn title_menu_action(app: &mut TuiApp, step_id: &str, label: &str) {
    let entries = app.composer_workflow_title_menu_entries_for_step_id(step_id);
    let selected = entries
        .iter()
        .position(|entry| format!("{entry:?}").contains(label))
        .unwrap_or_else(|| panic!("missing title menu entry {label}"));
    app.composer.popover = Some(ComposerPopover::WorkflowTitleMenu {
        step_id: step_id.to_owned(),
        selected,
    });
    app.handle_composer_popover_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
}

fn finish_large_preview(app: &mut TuiApp, width: u16) -> String {
    let start = std::time::Instant::now();
    loop {
        let text = render_to_text(app, width, 22);
        if !app.layouts_loading() {
            return text;
        }
        assert!(start.elapsed().as_secs() < 60);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn settings_label_definitions_row(
    app: &mut TuiApp,
    width: u16,
    height: u16,
) -> (Buffer, Rect, String) {
    let buffer = render_to_buffer(app, width, height);
    let hit = main_hit(app, |kind| {
        matches!(
            kind,
            MainContentHitKind::SettingsAction(SettingsAction::LabelDefinitions)
        )
    });
    let row = buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width);
    (buffer, hit.area, row)
}

fn settings_preference_bracket_value(row: &str) -> &str {
    let start = row.find('[').expect("preference value start") + 1;
    let end = row[start..]
        .find(']')
        .map(|offset| start + offset)
        .expect("preference value end");
    &row[start..end]
}

fn diff_word_tint_cases() -> Vec<(ThemePalette, Color, Color, Color, Color)> {
    use Color::Rgb;
    let custom_light = parse_tui_config(
        r##"{"theme":"light","colors":{
            "composer_bg":"#101010","diff_add_bg":"#005000",
            "diff_delete_bg":"#500000","diff_modify_bg":"#505000"
        }}"##,
    )
    .unwrap()
    .theme;
    let custom_high_contrast = parse_tui_config(
        r##"{"theme":"high-contrast","colors":{
            "composer_bg":"#101010","diff_add_bg":"#005000",
            "diff_delete_bg":"#500000","diff_modify_bg":"#505000"
        }}"##,
    )
    .unwrap()
    .theme;
    vec![
        (
            ThemePalette::default_theme(),
            Rgb(48, 27, 26),
            Rgb(26, 37, 27),
            Rgb(110, 58, 54),
            Rgb(48, 81, 49),
        ),
        (
            ThemePalette::dark(),
            Rgb(45, 24, 23),
            Rgb(23, 33, 23),
            Rgb(108, 55, 52),
            Rgb(45, 79, 46),
        ),
        (
            ThemePalette::light(),
            Rgb(255, 218, 218),
            Rgb(211, 242, 218),
            Rgb(216, 139, 139),
            Rgb(130, 196, 148),
        ),
        (
            ThemePalette::high_contrast(),
            Rgb(85, 0, 0),
            Rgb(0, 85, 0),
            Color::Red,
            Color::Green,
        ),
        (
            custom_light,
            Rgb(32, 12, 12),
            Rgb(12, 32, 12),
            Rgb(80, 0, 0),
            Rgb(0, 80, 0),
        ),
        (
            custom_high_contrast,
            Rgb(48, 8, 8),
            Rgb(8, 48, 8),
            Rgb(80, 0, 0),
            Rgb(0, 80, 0),
        ),
    ]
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

fn ordinary_text_key_events(text: &str) -> Vec<Event> {
    text.chars()
        .map(|ch| {
            let code = match ch {
                '\n' | '\r' => KeyCode::Enter,
                ch => KeyCode::Char(ch),
            };
            Event::Key(KeyEvent::new_with_kind(
                code,
                KeyModifiers::NONE,
                KeyEventKind::Press,
            ))
        })
        .collect()
}

fn handle_guarded_terminal_events_at(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<TaskEvent>,
    events: Vec<Event>,
    guard: &mut ComposerPlainEnterPasteGuard,
    now: Instant,
) {
    for event in events {
        for event in guard.push_event(app, event, now) {
            handle_terminal_event(app, app_tx, log_tx, event).unwrap();
        }
    }
}

fn assert_blank_suggest_features_launch(command: &str) {
    let (_temp, root) = temp_git_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root.clone());
    app.max_active_tasks = 0;
    app.composer.workflow_id = "ask".to_owned();
    app.composer.prompt = command.to_owned();

    app.handle_key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();

    assert_eq!(app.composer.prompt, "");
    assert_eq!(app.active_tasks.len(), 1, "error: {:?}", app.error_message);
    assert_eq!(app.pending_feature_suggestions.len(), 1);
    let active_key = *app.active_tasks.keys().next().unwrap();
    let active = app.active_tasks.get(&active_key).unwrap();
    assert_eq!(
        active.workflow_id,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID
    );
    assert_eq!(active.prompt.as_deref(), Some(""));
    let metadata = read_active_task_metadata(active);
    assert_eq!(
        metadata.workflow_id,
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID
    );
    assert!(metadata.favorite);
    assert_same_path(&metadata.target, &root);
    let input = metadata.input.as_ref().unwrap();
    assert_eq!(input.user_prompt, "");
    assert!(input.image_attachments.is_empty());
    let suggest = &input.input.as_ref().unwrap()["suggest_features"];
    assert_eq!(suggest["selected_workflow_id"], json!("ask"));
    assert_eq!(suggest["focus_prompt"], json!(""));
    let recent = RecentTask {
        metadata: metadata.clone(),
        task_dir: active.task_dir.as_ref().unwrap().clone(),
    };
    let task_id = metadata.id;
    assert_eq!(
        task_display_name(&recent),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        active_task_display_name(active, None),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert_eq!(
        active_task_display_name(active, Some(&recent)),
        SUGGEST_FEATURES_EMPTY_TASK_TITLE
    );
    assert!(
        app.palette_entries("forgra suggest").into_iter().any(
            |entry| matches!(entry.kind, PaletteEntryKind::ActiveTask(key) if key == active_key)
        )
    );
    app.recent_tasks.push(recent);
    assert!(
        app.palette_entries("forgra suggest")
            .into_iter()
            .any(|entry| matches!(entry.kind, PaletteEntryKind::RecentTask(id) if id == task_id))
    );
}

fn assert_single_step_ask(child: &TaskMetadata) {
    assert_eq!(child.workflow_id, "ask");
    let graph = child.graph.as_ref().unwrap();
    assert_eq!(graph.steps().len(), 1);
    let ask = graph.step("ask").unwrap();
    assert!(ask.required_artifacts.is_empty());
    assert_eq!(ask.prompt_catalog_id, "workflow.ask.ask");
    assert_eq!(ask.harness_role, Some(HarnessRole::WorkflowAsk));
    assert!(
        child
            .prompt_snapshot
            .as_ref()
            .unwrap()
            .templates
            .contains_key("workflow.ask.ask")
    );
}
