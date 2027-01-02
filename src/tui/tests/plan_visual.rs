use super::*;
use crate::artifacts::{Difficulty, PlanClassification};
use crate::harness_adapters::{
    HarnessAdapter, HarnessAdapterMap, HarnessOutput, HarnessRequest, HarnessResponse,
    HarnessStreamEvent,
};
use crate::tui::markdown::navigation::Request as ViewerRequest;
use crate::tui::model_images::Protocol;
use crate::workflows::types::{HarnessKind, HarnessRole, StepArtifactFormat};
use async_trait::async_trait;
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

fn png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

fn write_claude_ui_preview_config(root: &Utf8Path) {
    let dir = crate::artifacts::forgra_root(root);
    fs::create_dir_all(&dir).unwrap();
    let cfg = serde_json::json!({
        "harness_profiles": {
            "ui_preview_profile": {
                "harness": "claude",
                "model": "claude-test"
            }
        },
        "roles": {
            "ui_preview": "ui_preview_profile"
        }
    });
    fs::write(
        dir.join("config.json"),
        serde_json::to_string_pretty(&cfg).unwrap(),
    )
    .unwrap();
}

enum FakePlanVisualMode {
    Success {
        markdown: String,
        images: Vec<(String, Vec<u8>)>,
        progress_line: Option<String>,
        delay: Duration,
    },
    WaitForever {
        workspace_tx: Option<tokio::sync::mpsc::UnboundedSender<Utf8PathBuf>>,
    },
    Fail(String),
}

struct FakePlanVisualAdapter {
    calls: Arc<AtomicUsize>,
    mode: FakePlanVisualMode,
}

#[async_trait]
impl HarnessAdapter for FakePlanVisualAdapter {
    async fn execute(&self, request: HarnessRequest) -> anyhow::Result<HarnessResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.harness_role, Some(HarnessRole::UiPreview));
        assert_eq!(request.output_format, StepArtifactFormat::Markdown);
        match &self.mode {
            FakePlanVisualMode::Success {
                markdown,
                images,
                progress_line,
                delay,
            } => {
                if let Some(line) = progress_line
                    && let Some(tx) = &request.execution.output.event_sender
                {
                    let _ = tx.send(HarnessStreamEvent::Stdout {
                        step_id: request.step_id.clone(),
                        chunk: format!("{line}\n"),
                    });
                }
                if !delay.is_zero() {
                    tokio::select! {
                        _ = request.execution.control.cancellation_token.cancelled() => {
                            anyhow::bail!("cancelled");
                        }
                        _ = tokio::time::sleep(*delay) => {}
                    }
                }
                for (rel, bytes) in images {
                    fs::write(request.cwd.join("images").join(rel), bytes)?;
                }
                Ok(HarnessResponse {
                    output: Some(HarnessOutput::Markdown(markdown.clone())),
                    stdout: String::new(),
                    stderr: String::new(),
                    final_prompt: None,
                    user_question: None,
                    usage: crate::artifacts::StepUsageMetrics {
                        tokens_read: 500,
                        tokens_written: 250,
                        tokens_cached: 0,
                        ..Default::default()
                    },
                    request_usage: Vec::new(),
                    actual_invocation: Some(crate::artifacts::HarnessInvocationActual {
                        provider: Some("anthropic".into()),
                        model: Some("claude-sonnet-4-5".into()),
                        effort: Some("medium".into()),
                        ..Default::default()
                    }),
                })
            }
            FakePlanVisualMode::WaitForever { workspace_tx } => {
                if let Some(tx) = workspace_tx {
                    let _ = tx.send(request.cwd.clone());
                }
                request
                    .execution
                    .control
                    .cancellation_token
                    .cancelled()
                    .await;
                anyhow::bail!("cancelled")
            }
            FakePlanVisualMode::Fail(msg) => anyhow::bail!("{msg}"),
        }
    }
}

fn fake_adapters(adapter: Arc<dyn HarnessAdapter>) -> HarnessAdapterMap {
    let mut map = HarnessAdapterMap::default();
    for harness in [
        HarnessKind::Codex,
        HarnessKind::Antigravity,
        HarnessKind::OpenCode,
        HarnessKind::Claude,
        HarnessKind::Copilot,
        HarnessKind::Muse,
    ] {
        map.insert(harness, Arc::clone(&adapter));
    }
    map
}

fn click_rect(
    app: &mut TuiApp,
    rect: Rect,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    let x = rect.x + rect.width / 2;
    let y = rect.y;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), x, y),
        app_tx,
        log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), x, y),
        app_tx,
        log_tx,
    )
    .unwrap();
}

async fn pump_until_visual_finished(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let msg = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("timed out waiting for PlanVisualFinished")
            .expect("channel closed");
        let finished = matches!(msg, TuiMessage::PlanVisualFinished { .. });
        app.handle_tui_message_with_sender(msg, app_tx);
        if finished
            && !app
                .plan_visuals
                .values()
                .any(super::super::plan_visual::PlanVisualState::is_loading)
        {
            return;
        }
    }
}

fn render_without_flushing_cleanup(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            app.render(frame);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

async fn pump_model_images(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    rx: &mut mpsc::UnboundedReceiver<TuiMessage>,
    width: u16,
    height: u16,
    expected_count: usize,
) {
    let mut published = 0usize;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while published < expected_count {
        render_to_buffer(app, width, height);
        let msg = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("timed out waiting for ModelImage publication")
            .expect("channel closed");
        if matches!(msg, TuiMessage::ModelImage(_)) {
            published += 1;
        }
        app.handle_tui_message_with_sender(msg, app_tx);
    }
}

fn completed_plan_and_replan_task(root: &Utf8Path) -> RecentTask {
    let (task_id, _) = write_completed_markdown_result_task(
        root,
        "plan_implement_review",
        "plan",
        "Build visual summary",
        "# Original Plan\n\nStep 1: store.\n",
    );
    let store = ArtifactStore::open(root, task_id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let replan_dir = "02-replan";
    let replan_full = store.root().join(replan_dir);
    fs::create_dir_all(&replan_full).unwrap();
    fs::write(
        replan_full.join("replan.md"),
        "# Revised Replan\n\nStep 1: store.\nStep 2: render diagrams.\n",
    )
    .unwrap();
    let mut replan_exec = metadata.step_executions[0].clone();
    replan_exec.sequence = 2;
    replan_exec.step_id = "replan".into();
    replan_exec.execution_dir = replan_dir.into();
    replan_exec.role = Some(HarnessRole::Replan);
    replan_exec.difficulty = None;
    metadata.step_executions.push(replan_exec);
    store.replace_metadata(&metadata).unwrap();
    RecentTask {
        task_dir: store.root().to_owned(),
        metadata,
    }
}

#[test]
fn plan_visual_button_present_on_plan_and_replan_approval_and_completion_dialogs() {
    let (_temp, root) = temp_root();
    write_claude_ui_preview_config(&root);

    // 1. Live PlanApproval (plan)
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let metadata_before = fs::read_to_string(task_metadata_path(&run.task_dir)).unwrap();
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let text = render_to_text(&mut app, 140, 36);
    assert!(text.contains("[ Visual Summary ]"), "{text}");
    assert!(
        app.layout
            .approval_button_hits
            .iter()
            .any(|b| b.button == ApprovalButton::VisualSummary)
    );

    // 2. Live PlanApproval (replan)
    let replan_run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "replan",
        "Approve replan?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "replan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(2),
    );
    fs::write(
        step_artifact_path(&replan_run, "replan"),
        "# Replan\n\nUpdated steps.\n",
    )
    .unwrap();
    let mut replan_app = test_app(root.clone());
    replan_app.recent_tasks = vec![replan_run.clone()];
    replan_app.selected_task_card = Some(TaskCardSelection::Recent(replan_run.metadata.id));
    let replan_text = render_to_text(&mut replan_app, 140, 36);
    assert!(replan_text.contains("[ Visual Summary ]"), "{replan_text}");
    assert!(
        replan_app
            .layout
            .approval_button_hits
            .iter()
            .any(|b| b.button == ApprovalButton::VisualSummary)
    );

    // 3. Completed plan & replan step preview dialogs (CompletionResult::Plan)
    let completed = completed_plan_and_replan_task(&root);
    let origin = Some(TaskCardDialogOwner {
        scope: TaskDetailHitScope::Dashboard,
        selection: TaskCardSelection::Recent(completed.metadata.id),
    });
    for step_id in ["plan", "replan"] {
        let exec = completed.metadata.latest_step_execution(step_id);
        let dialog = CompletionResultDialog::for_step(&completed, step_id, exec, origin);
        assert!(
            matches!(dialog.result, CompletionResult::Plan(_)),
            "completed {step_id} step must load as CompletionResult::Plan"
        );
        if step_id == "replan" {
            let CompletionResult::Plan(doc) = &dialog.result else {
                unreachable!()
            };
            assert!(
                doc.has_comparison(),
                "completed replan preview should include plan-to-replan comparison"
            );
        }
        assert!(dialog.supports_visual_summary());
        assert!(
            dialog
                .buttons()
                .contains(&CompletionResultDialogButton::VisualSummary)
        );
        let mut preview_app = test_app(root.clone());
        preview_app.recent_tasks = vec![completed.clone()];
        preview_app.show_step_preview(dialog);
        let preview_text = render_to_text(&mut preview_app, 140, 36);
        assert!(
            preview_text.contains("[ Visual Summary ]"),
            "missing Visual Summary button on completed {step_id}:\n{preview_text}"
        );
        assert!(
            preview_app
                .layout
                .completion_result_button_hits
                .iter()
                .any(|b| b.button == CompletionResultDialogButton::VisualSummary)
        );
    }

    // Opening Plan dialogs never mutated task metadata.
    let metadata_after = fs::read_to_string(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata_before, metadata_after);
}

#[tokio::test]
async fn plan_visual_end_to_end_loading_ready_collapse_rerun_cancel_error_timeout_and_cache() {
    let (_temp, root) = temp_root();
    write_claude_ui_preview_config(&root);
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let metadata_before = fs::read_to_string(task_metadata_path(&run.task_dir)).unwrap();

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let calls = Arc::new(AtomicUsize::new(0));
    let secret = "ghp_1234567890abcdefghijklmnopqrstuvwxyzABCD";
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(app_tx.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::clone(&calls),
        mode: FakePlanVisualMode::Success {
            markdown: "## TL;DR\nArchitecture overview.\n\n![Architecture](images/arch.png)\n"
                .into(),
            images: vec![("arch.png".into(), png_bytes(16, 12, [40, 160, 220, 255]))],
            progress_line: Some(format!("Drawing diagram with {secret}")),
            delay: Duration::from_millis(60),
        },
    })));

    render_to_buffer(&mut app, 140, 42);
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .expect("Visual Summary button")
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);

    // Clicking Visual Summary never answers the checkpoint or dismisses the dialog.
    assert!(app.pending_user_question_dialog().is_some());
    assert!(
        app.next_animation_redraw_at(Instant::now()).is_some(),
        "loading visual summary should schedule animation redraws"
    );
    let loading_text = render_to_text(&mut app, 140, 42);
    assert!(loading_text.contains("▾ Visual Summary"), "{loading_text}");
    assert!(loading_text.contains("[ Cancel ]"), "{loading_text}");
    assert!(loading_text.contains("Claude"), "{loading_text}");
    assert!(!loading_text.contains(secret), "{loading_text}");

    // User collapses while running -> must stay collapsed as 1-row bar upon completion.
    let toggle_rect = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .expect("header toggle rect");
    click_rect(&mut app, toggle_rect, &app_tx, &log_tx);
    let collapsed_loading = render_to_text(&mut app, 140, 42);
    assert!(
        collapsed_loading.contains("▸ Visual Summary"),
        "{collapsed_loading}"
    );

    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let collapsed_ready = render_to_text(&mut app, 140, 42);
    assert!(
        collapsed_ready.contains("▸ Visual Summary") && collapsed_ready.contains("[ Re-run ]"),
        "respecting user collapse should show 1-row collapsed Ready bar:\n{collapsed_ready}"
    );
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_expanded
    );

    // Click ▸ Visual Summary toggle to expand Ready summary.
    let reopen_toggle = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .expect("collapsed bar toggle");
    click_rect(&mut app, reopen_toggle, &app_tx, &log_tx);
    let ready_text = render_to_text(&mut app, 140, 42);
    assert!(ready_text.contains("▾ Visual Summary"), "{ready_text}");
    assert!(
        ready_text.contains("Architecture overview."),
        "{ready_text}"
    );
    assert!(ready_text.contains("[ Re-run ]"), "{ready_text}");
    assert!(!ready_text.contains(secret), "{ready_text}");

    // Re-run bypasses cache and invokes adapter a second time.
    let (rerun_rect, rerun_kind) = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_action_button
        .expect("Re-run button");
    assert_eq!(rerun_kind, VisualHeaderAction::ReRun);
    click_rect(&mut app, rerun_rect, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // Task metadata and costs remain completely untouched!
    let metadata_after = fs::read_to_string(task_metadata_path(&run.task_dir)).unwrap();
    assert_eq!(metadata_before, metadata_after);

    // Fresh non-owning read-only TUI instance hits the on-disk cache without invoking adapter.
    let (ro_tx, mut ro_rx) = mpsc::unbounded_channel();
    let mut ro_app = test_app(root.clone());
    ro_app.workspace_owner = None;
    ro_app.runtime_tx = Some(ro_tx.clone());
    ro_app.recent_tasks = vec![run.clone()];
    ro_app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    ro_app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::clone(&calls),
        mode: FakePlanVisualMode::Fail("must not run on cache hit".into()),
    })));
    render_to_buffer(&mut ro_app, 140, 42);
    let ro_btn = ro_app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut ro_app, ro_btn, &ro_tx, &log_tx);
    pump_until_visual_finished(&mut ro_app, &ro_tx, &mut ro_rx).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "read-only cache hit must not invoke harness"
    );
    let ro_text = render_to_text(&mut ro_app, 140, 42);
    assert!(ro_text.contains("Architecture overview."), "{ro_text}");

    // Read-only cache miss surfaces status notice without spawning harness.
    let mut different_run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(3),
    );
    fs::write(
        step_artifact_path(&different_run, "plan"),
        "# Uncached Plan\n",
    )
    .unwrap();
    different_run.metadata = ArtifactStore::open(&root, different_run.metadata.id)
        .unwrap()
        .read_metadata()
        .unwrap();
    let mut ro_miss_app = test_app(root.clone());
    ro_miss_app.workspace_owner = None;
    let (miss_tx, mut miss_rx) = mpsc::unbounded_channel();
    ro_miss_app.runtime_tx = Some(miss_tx.clone());
    ro_miss_app.recent_tasks = vec![different_run.clone()];
    ro_miss_app.selected_task_card = Some(TaskCardSelection::Recent(different_run.metadata.id));
    ro_miss_app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::clone(&calls),
        mode: FakePlanVisualMode::Fail("must not run read-only".into()),
    })));
    render_to_buffer(&mut ro_miss_app, 140, 42);
    let miss_btn = ro_miss_app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut ro_miss_app, miss_btn, &miss_tx, &log_tx);
    pump_until_visual_finished(&mut ro_miss_app, &miss_tx, &mut miss_rx).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(
        ro_miss_app
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("read-only"))
    );

    // Cancel button stops in-flight job and shows [ Retry ].
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::unbounded_channel();
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::clone(&calls),
        mode: FakePlanVisualMode::WaitForever {
            workspace_tx: Some(ws_tx),
        },
    })));
    let (rerun_rect, _) = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_action_button
        .unwrap();
    click_rect(&mut app, rerun_rect, &app_tx, &log_tx);
    let created_ws = tokio::time::timeout(Duration::from_secs(3), ws_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(created_ws.is_dir());
    render_to_buffer(&mut app, 140, 42);
    let (cancel_rect, cancel_kind) = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_action_button
        .unwrap();
    assert_eq!(cancel_kind, VisualHeaderAction::Cancel);
    click_rect(&mut app, cancel_rect, &app_tx, &log_tx);
    let cancelled_text = render_to_text(&mut app, 140, 42);
    assert!(
        cancelled_text.contains("Visual summary cancelled."),
        "{cancelled_text}"
    );
    assert!(cancelled_text.contains("[ Retry ]"), "{cancelled_text}");
    // Wait briefly for the cancelled background task to run RAII cleanup.
    for _ in 0..40 {
        if !created_ws.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !created_ws.exists(),
        "cancelling must remove isolated workspace {created_ws}"
    );

    // Error state shows redacted error + [ Retry ].
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::clone(&calls),
        mode: FakePlanVisualMode::Fail(format!("backend blew up with {secret}")),
    })));
    let (retry_rect, _) = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_action_button
        .unwrap();
    click_rect(&mut app, retry_rect, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    let err_text = render_to_text(&mut app, 140, 42);
    assert!(err_text.contains("backend blew up"), "{err_text}");
    assert!(!err_text.contains(secret), "{err_text}");
    assert!(err_text.contains("[ Retry ]"), "{err_text}");

    // Timeout state shows timeout notice + [ Retry ].
    app.plan_visual_timeout = Some(Duration::from_millis(60));
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::clone(&calls),
        mode: FakePlanVisualMode::WaitForever { workspace_tx: None },
    })));
    let (retry_rect, _) = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_action_button
        .unwrap();
    click_rect(&mut app, retry_rect, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    let timeout_text = render_to_text(&mut app, 140, 42);
    assert!(timeout_text.contains("timed out"), "{timeout_text}");
    assert!(timeout_text.contains("[ Retry ]"), "{timeout_text}");
}

#[tokio::test]
async fn plan_visual_layout_focus_scroll_difficulty_exclusion_and_compact_fallback() {
    let (_temp, root) = temp_root();
    write_claude_ui_preview_config(&root);
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(60)).unwrap();
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.step_executions[0].difficulty = Some(PlanClassification::Classified {
        difficulty: Difficulty::High,
        reason: "Multiple subsystems with strict invariants.".into(),
    });
    store.replace_metadata(&metadata).unwrap();
    run.metadata = metadata;

    let long_summary: String = (1..=40)
        .map(|i| format!("Summary line {i:02} explaining component flow.\n"))
        .collect();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(app_tx.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: format!("## TL;DR\n\n{long_summary}"),
            images: Vec::new(),
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));

    // Initially Difficulty is expanded.
    let initial = render_to_text(&mut app, 130, 38);
    assert!(initial.contains("Why this rating?"), "{initial}");
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .expanded
    );

    // Expanding Visual Summary collapses Difficulty (mutual exclusion).
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;

    let expanded = render_to_text(&mut app, 130, 38);
    assert!(expanded.contains("▾ Visual Summary"), "{expanded}");
    assert!(!expanded.contains("Why this rating?"), "{expanded}");
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .expanded
    );

    // Tab switches focus to Visual Summary; Down scrolls Visual Summary independently;
    // pressing `C` while focused on Visual Summary must NOT approve the Plan!
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .focus_visual
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.pending_user_question_dialog().is_some(),
        "Plan approval shortcut `c` must be isolated while Visual Summary has focus"
    );
    assert_eq!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_scroll,
        2
    );
    assert_eq!(approval_body_scroll(&app), 0);

    // Mouse wheel over Visual Summary scrolls it; wheel over Plan body scrolls Plan body.
    render_to_buffer(&mut app, 130, 38);
    let vis_area = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_hit
        .as_ref()
        .unwrap()
        .dialog_area;
    let plan_area = app.layout.approval_body_hit.as_ref().unwrap().body_area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::ScrollDown, vis_area.x + 2, vis_area.y + 1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_scroll
            > 2
    );
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::ScrollDown, plan_area.x + 2, plan_area.y + 1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(approval_body_scroll(&app) > 0);

    // BackTab returns focus to Plan body; pressing `D` expands Difficulty and collapses Visual Summary to 1-row bar.
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .focus_visual
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let both = render_to_text(&mut app, 130, 38);
    assert!(both.contains("Why this rating?"), "{both}");
    assert!(both.contains("▸ Visual Summary"), "{both}");

    // Compact viewport fallback enters full-modal Visual Summary and exits via Esc without closing Plan dialog.
    let bar_toggle = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .unwrap();
    click_rect(&mut app, bar_toggle, &app_tx, &log_tx);
    let compact_text = render_to_text(&mut app, 70, 12);
    assert!(compact_text.contains("▾ Visual Summary"), "{compact_text}");
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_compact
    );
    assert!(app.layout.approval_body_hit.is_none());
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.pending_user_question_dialog().is_some(),
        "Esc in compact Visual Summary should collapse back to Plan body, not close dialog"
    );
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_expanded
    );
}

#[tokio::test]
async fn plan_visual_images_modes_viewer_degradation_and_kitty_cleanup() {
    let (_temp, root) = temp_root();
    write_claude_ui_preview_config(&root);
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let img1 = png_bytes(32, 24, [20, 140, 220, 255]);
    let img2 = png_bytes(32, 24, [220, 80, 40, 255]);
    let digest1 = crate::hashing::sha256_hex(&img1);
    let digest2 = crate::hashing::sha256_hex(&img2);
    let filler: String = (1..=45)
        .map(|i| format!("- Tail prose item {i:02}.\n"))
        .collect();
    let markdown = format!(
        "## TL;DR\nSummary.\n\n\
         ![Architecture](images/arch.png)\n\n\
         ![Broken](../escape.png)\n\n\
         ![Flow](./images/flow.png)\n\n\
         {filler}"
    );

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(app_tx.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown,
            images: vec![("arch.png".into(), img1), ("flow.png".into(), img2)],
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));

    render_to_buffer(&mut app, 130, 44);
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;

    // 1. ModelImages::Labels mode renders clickable labels and inline unavailable notice.
    app.images.mode = ModelImages::Labels;
    let labels_text = render_to_text(&mut app, 130, 44);
    assert!(
        labels_text.contains("[image: Architecture]"),
        "{labels_text}"
    );
    assert!(labels_text.contains("[image unavailable:"), "{labels_text}");
    assert!(labels_text.contains("[image: Flow]"), "{labels_text}");

    // 2. ModelImages::Blocks mode decodes images off-thread and renders half-block `▀`.
    app.images.mode = ModelImages::Blocks;
    app.icon_mode = IconMode::Unicode;
    pump_model_images(&mut app, &app_tx, &mut app_rx, 130, 44, 2).await;
    let blocks_buf = render_to_buffer(&mut app, 130, 44);
    assert!(
        text_position(&blocks_buf, "▀").is_some(),
        "expected half-block diagram pixels:\n{}",
        buffer_to_text(&blocks_buf)
    );

    // 3. Clicking rendered diagram AND keyboard `O` / `2` open exact content-addressed PNG via test_viewer.
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
    let (img_x, img_y) = text_position(&blocks_buf, "▀").unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), img_x, img_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Up(MouseButton::Left), img_x, img_y),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let clicked = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    match clicked {
        ViewerRequest::Registered(path) => {
            assert!(
                path.as_str().contains(&digest1) || path.as_str().contains(&digest2),
                "unexpected clicked path {path}"
            );
        }
        other => panic!("expected Registered viewer request, got {other:?}"),
    }

    // Focus Visual Summary and press `O` (diagram #1) and `2` (diagram #2).
    app.user_question_state
        .as_mut()
        .unwrap()
        .plan_reading
        .focus_visual = true;
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let opened_o = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(
        matches!(opened_o, ViewerRequest::Registered(ref p) if p.as_str().contains(&digest1)),
        "expected diagram #1 ({digest1}), got {opened_o:?}"
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let opened_2 = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(
        matches!(opened_2, ViewerRequest::Registered(ref p) if p.as_str().contains(&digest2)),
        "expected diagram #2 ({digest2}), got {opened_2:?}"
    );

    // 4. Kitty graphics mode emits delete escape sequences on scroll-out, collapse, and dialog close!
    app.images.mode = ModelImages::Auto;
    app.images.native = Some(Protocol::Kitty);
    app.images.invalidate();
    pump_model_images(&mut app, &app_tx, &mut app_rx, 130, 44, 2).await;
    let kitty_buf = render_without_flushing_cleanup(&mut app, 130, 44);
    assert!(
        (0..kitty_buf.area.height)
            .any(|y| (0..kitty_buf.area.width)
                .any(|x| kitty_buf[(x, y)].symbol().contains("\x1b_Ga=T"))),
        "expected Kitty graphics placement in buffer"
    );
    let _ = app.images.take_kitty_cleanup();

    // 4a. Scrolling diagram out of view emits Kitty delete.
    app.user_question_state
        .as_mut()
        .unwrap()
        .plan_reading
        .visual_scroll = 35;
    render_without_flushing_cleanup(&mut app, 130, 44);
    let scroll_cleanup = app.images.take_kitty_cleanup();
    assert!(
        scroll_cleanup.contains("\x1b_Ga=d,d=I,i="),
        "scrolling diagram out of view must emit Kitty delete: {scroll_cleanup:?}"
    );

    // 4b. Scroll back to top, repaint Kitty, then collapse Visual Summary -> emits Kitty delete.
    app.user_question_state
        .as_mut()
        .unwrap()
        .plan_reading
        .visual_scroll = 0;
    render_without_flushing_cleanup(&mut app, 130, 44);
    let _ = app.images.take_kitty_cleanup();
    let toggle = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .unwrap();
    click_rect(&mut app, toggle, &app_tx, &log_tx);
    render_without_flushing_cleanup(&mut app, 130, 44);
    let collapse_cleanup = app.images.take_kitty_cleanup();
    assert!(
        collapse_cleanup.contains("\x1b_Ga=d,d=I,i="),
        "collapsing Visual Summary must emit Kitty delete: {collapse_cleanup:?}"
    );

    // 4c. Re-expand, repaint Kitty, then dismiss Plan dialog -> emits Kitty delete.
    let reopen = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .unwrap();
    click_rect(&mut app, reopen, &app_tx, &log_tx);
    render_without_flushing_cleanup(&mut app, 130, 44);
    let _ = app.images.take_kitty_cleanup();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_without_flushing_cleanup(&mut app, 130, 44);
    let close_cleanup = app.images.take_kitty_cleanup();
    assert!(
        close_cleanup.contains("\x1b_Ga=d,d=I,i="),
        "closing Plan dialog must emit Kitty delete: {close_cleanup:?}"
    );
}

#[tokio::test]
async fn plan_visual_zero_image_warning_and_close_cancels_in_flight_workspace() {
    let (_temp, root) = temp_root();
    write_claude_ui_preview_config(&root);
    let completed = completed_plan_and_replan_task(&root);
    let origin = Some(TaskCardDialogOwner {
        scope: TaskDetailHitScope::Dashboard,
        selection: TaskCardSelection::Recent(completed.metadata.id),
    });

    // 1. 0-image prose response shows visible warning banner on completed Replan dialog.
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(app_tx.clone());
    app.recent_tasks = vec![completed.clone()];
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: "## TL;DR\nProse-only summary without diagrams.\n".into(),
            images: Vec::new(),
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));
    let replan_exec = completed.metadata.latest_step_execution("replan");
    app.show_step_preview(CompletionResultDialog::for_step(
        &completed,
        "replan",
        replan_exec,
        origin,
    ));
    render_to_buffer(&mut app, 130, 40);
    let vis_btn = app
        .layout
        .completion_result_button_hits
        .iter()
        .find(|b| b.button == CompletionResultDialogButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, vis_btn, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    let text = render_to_text(&mut app, 130, 40);
    assert!(
        text.contains("No valid diagram images were generated"),
        "expected visible 0-image warning banner:\n{text}"
    );
    assert!(text.contains("Prose-only summary"), "{text}");

    // 2. Closing dialog while a job is running cancels it and removes workspace/.
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::unbounded_channel();
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::WaitForever {
            workspace_tx: Some(ws_tx),
        },
    })));
    let (rerun_rect, _) = app
        .pending_completion_result_dialog()
        .unwrap()
        .plan_reading
        .visual_action_button
        .unwrap();
    click_rect(&mut app, rerun_rect, &app_tx, &log_tx);
    let ws = tokio::time::timeout(Duration::from_secs(3), ws_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(ws.is_dir());

    // Dismiss CompletionResult via [ Close ] button.
    render_to_buffer(&mut app, 130, 40);
    let close_btn = app
        .layout
        .completion_result_button_hits
        .iter()
        .find(|b| b.button == CompletionResultDialogButton::Close)
        .unwrap()
        .area;
    click_rect(&mut app, close_btn, &app_tx, &log_tx);
    assert!(app.pending_completion_result_dialog().is_none());
    for _ in 0..40 {
        if !ws.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !ws.exists(),
        "dismissing Plan dialog must cancel in-flight job and clean up {ws}"
    );
}

#[tokio::test]
async fn plan_visual_zero_ui_thread_disk_io() {
    let (_temp, root) = temp_root();
    write_claude_ui_preview_config(&root);
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(app_tx.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: "## TL;DR\nDisk-free check.\n\n![Arch](images/arch.png)\n".into(),
            images: vec![("arch.png".into(), png_bytes(24, 16, [50, 180, 90, 255]))],
            progress_line: None,
            delay: Duration::from_millis(30),
        },
    })));

    // Cold Plan dialog render (lazy cache: zero disk I/O on open).
    let visual_btn = {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 130, 40);
        app.layout
            .approval_button_hits
            .iter()
            .find(|b| b.button == ApprovalButton::VisualSummary)
            .unwrap()
            .area
    };

    // Click triggers off-thread job without UI-thread disk I/O; render Loading disk-free.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        click_rect(&mut app, visual_btn, &app_tx, &log_tx);
        render_to_buffer(&mut app, 130, 40);
    }

    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;

    // Cold Ready frame (enqueues background image decode, zero UI-thread disk I/O).
    {
        let _guard = super::super::guarded_fs::forbid_io();
        app.images.mode = ModelImages::Blocks;
        render_to_buffer(&mut app, 130, 40);
    }
    pump_model_images(&mut app, &app_tx, &mut app_rx, 130, 40, 1).await;

    // Warm Ready frames: render, Tab focus, scroll, resize into/out of compact, collapse, Labels mode, ASCII mode, Esc close.
    {
        let _guard = super::super::guarded_fs::forbid_io();
        render_to_buffer(&mut app, 130, 40);
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        render_to_buffer(&mut app, 130, 40);
        render_to_buffer(&mut app, 65, 12);
        render_to_buffer(&mut app, 130, 40);
        app.icon_mode = IconMode::Ascii;
        app.images.mode = ModelImages::Labels;
        render_to_buffer(&mut app, 130, 40);
        let toggle = app
            .user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_header_toggle
            .unwrap();
        click_rect(&mut app, toggle, &app_tx, &log_tx);
        render_to_buffer(&mut app, 130, 40);
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        render_to_buffer(&mut app, 130, 40);
    }
}

#[tokio::test]
async fn plan_visual_regressions_draft_reopen_compact_difficulty_tight_cap_spaced_image_and_key_release()
 {
    let (_temp, root) = temp_root();
    write_claude_ui_preview_config(&root);
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "approval",
        "Continue?",
        UserQuestionPresentation::PlanApproval {
            plan_step: "plan".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    fs::write(step_artifact_path(&run, "plan"), numbered_plan_lines(30)).unwrap();
    let store = ArtifactStore::open(&root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.step_executions[0].difficulty = Some(PlanClassification::Classified {
        difficulty: Difficulty::High,
        reason: "Multi-subsystem invariants.".into(),
    });
    store.replace_metadata(&metadata).unwrap();
    run.metadata = metadata;

    let img_spaced = png_bytes(24, 16, [90, 140, 220, 255]);
    let img_second = png_bytes(24, 16, [220, 120, 60, 255]);
    let digest_spaced = crate::hashing::sha256_hex(&img_spaced);
    let digest_second = crate::hashing::sha256_hex(&img_second);

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(app_tx.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));

    // 1. Start in compact Difficulty mode (short terminal), switch to Visual Summary,
    // resize taller, then toggle Difficulty (`D`) -> Difficulty must expand cleanly
    // rather than remaining stuck in stale `compact == true`.
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: "## TL;DR\nSummary.\n\n![Spaced](<images/my flow (1).png>)\n\n![Second](images/second.png)\n"
                .into(),
            images: vec![
                ("my flow (1).png".into(), img_spaced),
                ("second.png".into(), img_second),
            ],
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));
    let short_text = render_to_text(&mut app, 90, 11);
    assert!(
        !short_text.contains("Why this rating?")
            && app
                .user_question_state
                .as_ref()
                .unwrap()
                .plan_reading
                .expanded,
        "expected compact Difficulty (hidden on short terminal despite expanded=true):\n{short_text}"
    );
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;

    // Resize taller and verify both spaced & second diagrams map 1:1 in viewer order.
    render_to_buffer(&mut app, 130, 42);
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let opened_1 = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(
        matches!(opened_1, ViewerRequest::Registered(ref p) if p.as_str().contains(&digest_spaced)),
        "diagram #1 should open spaced image ({digest_spaced}), got {opened_1:?}"
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let opened_2 = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(
        matches!(opened_2, ViewerRequest::Registered(ref p) if p.as_str().contains(&digest_second)),
        "diagram #2 should open second image ({digest_second}), got {opened_2:?}"
    );

    // 2. Dismissing while focused on Ready Visual Summary and reopening restores Ready
    // summary with `focus_visual == false`.
    let q_key = app.pending_user_question_dialog().unwrap().key.clone();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());
    app.dismissed_user_questions.remove(&q_key);
    let reopened = app.pending_user_question_dialog().unwrap();
    let restored = app.ensure_user_question_state(&reopened);
    assert!(
        !restored.plan_reading.focus_visual,
        "reopening a dismissed approval must reset focus_visual to false"
    );
    assert!(
        restored.plan_reading.visual_expanded,
        "reopening with a Ready session visual summary keeps it expanded"
    );

    // 3. Pressing `D` on the taller viewport expands Difficulty (not stuck in stale compact).
    render_to_buffer(&mut app, 130, 42);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let diff_text = render_to_text(&mut app, 130, 42);
    assert!(
        diff_text.contains("Why this rating?"),
        "Difficulty should expand after compact -> Visual Summary -> taller resize:\n{diff_text}"
    );

    // 4. Dismissing while Loading removes the in-flight job and resets `visual_expanded` on reopen.
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::WaitForever { workspace_tx: None },
    })));
    app.trigger_plan_visual_summary(false, true);
    let loading_text = render_to_text(&mut app, 130, 42);
    assert!(
        !loading_text.contains("R re-run"),
        "Loading focus hint must not advertise R re-run:\n{loading_text}"
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    app.dismissed_user_questions.remove(&q_key);
    let reopened_after_loading = app.pending_user_question_dialog().unwrap();
    let restored_after_loading = app.ensure_user_question_state(&reopened_after_loading);
    assert!(!restored_after_loading.plan_reading.visual_expanded);
    assert!(!restored_after_loading.plan_reading.focus_visual);

    // 5. Tight viewport where cap == 5 for a Ready visual summary must still keep
    // Plan approval footer buttons intact (upper height <= cap <= popup.height - minimum).
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: "## TL;DR\nLine 1\n\nLine 2\n\nLine 3\n\nLine 4\n".into(),
            images: Vec::new(),
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));
    app.trigger_plan_visual_summary(false, true);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    for height in 12..=22 {
        render_to_buffer(&mut app, 120, height);
        let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
        if !reading.visual_compact {
            assert!(
                !app.layout.approval_button_hits.is_empty(),
                "non-compact Visual Summary at height {height} must preserve Plan footer buttons"
            );
        }
    }

    // 6. Key-release events on completed Plan preview with focused Visual Summary are ignored.
    let completed = completed_plan_and_replan_task(&root);
    let origin = Some(TaskCardDialogOwner {
        scope: TaskDetailHitScope::Dashboard,
        selection: TaskCardSelection::Recent(completed.metadata.id),
    });
    let mut preview_app = test_app(root.clone());
    preview_app.runtime_tx = Some(app_tx.clone());
    preview_app.recent_tasks = vec![completed.clone()];
    preview_app.show_step_preview(CompletionResultDialog::for_step(
        &completed,
        "plan",
        completed.metadata.latest_step_execution("plan"),
        origin,
    ));
    render_to_buffer(&mut preview_app, 120, 36);
    let release_esc = KeyEvent {
        code: KeyCode::Esc,
        modifiers: KeyModifiers::NONE,
        kind: crossterm::event::KeyEventKind::Release,
        state: crossterm::event::KeyEventState::NONE,
    };
    preview_app.handle_completion_result_dialog_key(release_esc);
    assert!(
        preview_app.pending_completion_result_dialog().is_some(),
        "KeyEventKind::Release must not dismiss completed Plan preview dialog"
    );
}
