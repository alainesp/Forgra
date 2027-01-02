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

    let long_summary: String = (1..=45)
        .map(|i| format!("- Summary line {i:02} explaining component flow.\n"))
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

    // Expanding Visual Summary collapses Difficulty (mutual exclusion) and
    // auto-collapses Plan to a 1-row bar with Visual Summary focused.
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
    assert!(expanded.contains("▸ Plan Checkpoint"), "{expanded}");
    assert!(expanded.contains("Difficulty: 7–8/10"), "{expanded}");
    assert!(!expanded.contains("Why this rating?"), "{expanded}");
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .expanded
    );
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .focus_visual
    );
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .plan_collapsed
    );
    assert!(app.layout.approval_body_hit.is_none());
    assert!(app.layout.approval_button_hits.is_empty());

    // Down scrolls Visual Summary independently; pressing `C` while focused on
    // Visual Summary must NOT approve the Plan!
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

    // Mouse wheel over Visual Summary scrolls it.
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

    // BackTab collapses Visual Summary to 1-row bar and expands Plan; wheel scrolls Plan body.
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
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_expanded
    );
    let plan_expanded = render_to_text(&mut app, 130, 38);
    assert!(
        plan_expanded.contains("▸ Visual Summary"),
        "{plan_expanded}"
    );
    let plan_area = app.layout.approval_body_hit.as_ref().unwrap().body_area;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::ScrollDown, plan_area.x + 2, plan_area.y + 1),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(approval_body_scroll(&app) > 0);

    // Pressing `D` expands Difficulty alongside the collapsed 1-row Visual Summary bar;
    // Tab while Difficulty is expanded toggles focus between Plan and Difficulty rather than Visual Summary.
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let both = render_to_text(&mut app, 130, 38);
    assert!(both.contains("Why this rating?"), "{both}");
    assert!(both.contains("▸ Visual Summary"), "{both}");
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
            .focus_rating,
        "Tab while Difficulty is expanded must focus Difficulty, not open Visual Summary"
    );
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_expanded
    );

    // Re-expand Visual Summary on a short viewport: Esc immediately dismisses the dialog.
    let bar_toggle = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .unwrap();
    click_rect(&mut app, bar_toggle, &app_tx, &log_tx);
    let short_ready_text = render_to_text(&mut app, 70, 12);
    assert!(
        short_ready_text.contains("▾ Visual Summary"),
        "{short_ready_text}"
    );
    assert!(
        short_ready_text.contains("▸ Plan Checkpoint"),
        "{short_ready_text}"
    );
    assert!(app.layout.approval_body_hit.is_none());
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.pending_user_question_dialog().is_none(),
        "Esc while Visual Summary is expanded must immediately dismiss the Plan dialog"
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

    // Resize taller and verify Ready Visual Summary is already focused and both
    // spaced & second diagrams map 1:1 in viewer order.
    render_to_buffer(&mut app, 130, 42);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .focus_visual
    );
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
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

    // 2. Dismissing while focused on Ready Visual Summary and reopening restores
    // expanded Ready summary with collapsed Plan and `focus_visual == true`.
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
        restored.plan_reading.focus_visual,
        "reopening a dismissed approval with expanded Ready Visual Summary must restore focus_visual"
    );
    assert!(
        restored.plan_reading.visual_expanded,
        "reopening with a Ready session visual summary keeps it expanded"
    );
    assert!(restored.plan_reading.plan_collapsed);

    // 3. Switch back to Plan via Tab, then press `D` on the taller viewport to expand
    // Difficulty (not stuck in stale compact).
    render_to_buffer(&mut app, 130, 42);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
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
        "Loading must not advertise R re-run:\n{loading_text}"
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

    // 5. Across tight-to-medium viewports, expanded Ready Visual Summary cleanly
    // collapses Plan to its 1-row bar (and omits the bar only when popup.height < 4).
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
        assert!(reading.plan_collapsed, "height {height}");
        assert!(reading.plan_collapsed_bar.is_some(), "height {height}");
        assert!(
            app.layout.approval_button_hits.is_empty(),
            "height {height}"
        );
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

#[tokio::test]
async fn plan_visual_generating_state_running_icon_compact_box_and_collapsed_bar() {
    use crate::tui::shared::{override_tui_running_status_frame, tui_running_status_icon};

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
        mode: FakePlanVisualMode::WaitForever { workspace_tx: None },
    })));

    render_to_buffer(&mut app, 130, 38);
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);

    // Send a streamed progress callback and verify it never leaks into the 3-row box body.
    let key = app.active_plan_visual_key(false).unwrap();
    let visual_id = app.plan_visuals.get(&key).unwrap().visual_id().unwrap();
    app.handle_tui_message_with_sender(
        TuiMessage::PlanVisualProgress {
            key,
            visual_id,
            detail: "Streaming verbose step output".into(),
        },
        &app_tx,
    );

    for (mode, expected_label) in [
        (IconMode::Unicode, "Generating visual summary…"),
        (IconMode::Ascii, "Generating visual summary..."),
    ] {
        app.icon_mode = mode;
        for frame_idx in 0..4 {
            let _guard = override_tui_running_status_frame(frame_idx);
            let expected_icon = tui_running_status_icon(mode, frame_idx);
            let text = render_to_text(&mut app, 130, 38);
            assert!(
                text.contains(&format!("{expected_icon} {expected_label}")),
                "mode={mode:?} frame={frame_idx} missing running icon + label:\n{text}"
            );
            assert!(
                !text.contains("Model:"),
                "Model: line must be removed:\n{text}"
            );
            assert!(
                !text.contains("Checking cache"),
                "Checking cache flash must be removed:\n{text}"
            );
            assert!(
                !text.contains("Streaming verbose step output"),
                "streamed progress lines must not render in generating body:\n{text}"
            );
            assert!(text.contains("[ Cancel ]"), "{text}");

            let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
            let vis_hit = reading.visual_hit.as_ref().expect("loading visual hit");
            assert_eq!(
                vis_hit.dialog_area.height, 3,
                "generating panel height must be strictly 3 rows"
            );
            assert!(!reading.plan_collapsed, "Plan stays expanded while Loading");
            assert!(
                !reading.focus_visual,
                "Loading must not steal focus from Plan"
            );
            assert!(
                app.layout.approval_body_hit.is_some(),
                "Plan body must stay visible below generating box"
            );
            assert!(
                !app.layout.approval_button_hits.is_empty(),
                "Plan footer buttons must stay visible below generating box"
            );
        }
    }

    // Collapse to 1-row bar during Loading: assert running icon + label + [ Cancel ].
    let toggle = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .unwrap();
    click_rect(&mut app, toggle, &app_tx, &log_tx);
    for (mode, expected_prefix) in [
        (IconMode::Unicode, "Generating visual summary…"),
        (IconMode::Ascii, "Generating visual summary..."),
    ] {
        app.icon_mode = mode;
        for frame_idx in 0..4 {
            let _guard = override_tui_running_status_frame(frame_idx);
            let expected_icon = tui_running_status_icon(mode, frame_idx);
            let collapsed = render_to_text(&mut app, 130, 38);
            assert!(
                collapsed.contains(&format!("{expected_icon} {expected_prefix}")),
                "collapsed Loading bar missing running icon ({mode:?} frame {frame_idx}):\n{collapsed}"
            );
            assert!(collapsed.contains("[ Cancel ]"), "{collapsed}");
        }
    }

    // Cancel and drain any pending message cleanly.
    app.cancel_plan_visual_for_active(false);
    while app_rx.try_recv().is_ok() {}
}

#[tokio::test]
async fn plan_visual_ready_accordion_plan_collapse_tab_reject_guard_rerun_and_bottom_hint() {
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
        reason: "Careful coordination across modules.".into(),
    });
    store.replace_metadata(&metadata).unwrap();
    run.metadata = metadata;

    let img = png_bytes(48, 32, [40, 150, 210, 255]);
    let digest = crate::hashing::sha256_hex(&img);
    let filler: String = (1..=45)
        .map(|i| format!("- Detail row {i:02} describing subsystem transitions.\n"))
        .collect();
    let markdown = format!("## TL;DR\nSummary.\n\n![System Map](images/map.png)\n\n{filler}");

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
            images: vec![("map.png".into(), img)],
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));

    render_to_buffer(&mut app, 130, 38);
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;

    let ready_text = render_to_text(&mut app, 130, 38);
    // Plan collapsed to 1-row bar with Difficulty badge; Visual Summary gets popup.height - 1 rows.
    assert!(ready_text.contains("▾ Visual Summary"), "{ready_text}");
    assert!(ready_text.contains("▸ Plan Checkpoint"), "{ready_text}");
    assert!(ready_text.contains("Difficulty: 7–8/10"), "{ready_text}");
    let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
    let vis_rect = reading.visual_hit.as_ref().unwrap().dialog_area;
    let plan_bar = reading.plan_collapsed_bar.expect("collapsed Plan bar rect");
    assert_eq!(plan_bar.height, 1);
    assert_eq!(vis_rect.bottom(), plan_bar.y);

    // Bottom border shows ONLY `Tab plan` + right-aligned scroll counter, removing legacy hints.
    assert!(ready_text.contains(" Tab plan "), "{ready_text}");
    assert!(ready_text.contains(" 1-"), "{ready_text}");
    for forbidden in ["O open", "1-3 diagram", "R re-run", "R retry", "Esc back"] {
        assert!(
            !ready_text.contains(forbidden),
            "bottom border must not show legacy hint {forbidden:?}:\n{ready_text}"
        );
    }

    // Quiet shortcuts (`O`, `Enter`, `1`) still work while focused on Visual Summary.
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
    for key in [
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
    ] {
        app.handle_user_question_key(key, &app_tx, &log_tx).unwrap();
        let req = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            matches!(req, ViewerRequest::Registered(ref p) if p.as_str().contains(&digest)),
            "shortcut {key:?} must open diagram ({digest}), got {req:?}"
        );
    }

    // Clicking the 1-row `▸ Plan Checkpoint` bar expands Plan and collapses Visual Summary.
    click_rect(&mut app, plan_bar, &app_tx, &log_tx);
    let back_to_plan = render_to_text(&mut app, 130, 38);
    assert!(back_to_plan.contains("▸ Visual Summary"), "{back_to_plan}");
    assert!(!app.layout.approval_button_hits.is_empty());
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .plan_collapsed
    );

    // Pressing Tab from Plan (Difficulty closed, not editing feedback) re-expands Visual Summary & collapses Plan.
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_buffer(&mut app, 130, 38);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .plan_collapsed
    );

    // Clicking `▾ Visual Summary` collapses Visual Summary & expands Plan.
    let vis_toggle = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_header_toggle
        .unwrap();
    click_rect(&mut app, vis_toggle, &app_tx, &log_tx);
    render_to_buffer(&mut app, 130, 38);
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_expanded
    );
    assert!(!app.layout.approval_button_hits.is_empty());

    // Entering Reject feedback guards Tab so it never collapses Plan or opens Visual Summary.
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_buffer(&mut app, 130, 38);
    assert!(
        !app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .visual_expanded,
        "Tab while editing Reject feedback must not open Visual Summary or collapse Plan"
    );
    app.plan_approval_feedback = None;

    // Flip back to Visual Summary via Tab, then press `R` -> re-expands Plan below 3-row Loading box,
    // and re-collapses Plan once the new run finishes Ready.
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: "## Refreshed\nUpdated visual summary.\n".into(),
            images: Vec::new(),
            progress_line: None,
            delay: Duration::from_millis(60),
        },
    })));
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_buffer(&mut app, 130, 38);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .focus_visual
    );
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_buffer(&mut app, 130, 38);
    {
        let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
        assert!(
            !reading.plan_collapsed,
            "Re-run must re-expand Plan while Loading"
        );
        assert_eq!(reading.visual_hit.as_ref().unwrap().dialog_area.height, 3);
        assert!(!app.layout.approval_button_hits.is_empty());
    }
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    render_to_buffer(&mut app, 130, 38);
    assert!(
        app.user_question_state
            .as_ref()
            .unwrap()
            .plan_reading
            .plan_collapsed,
        "Completing Re-run as Ready must collapse Plan again"
    );

    // Drop `app` so the workspace owner lock is released before opening `preview_app`.
    drop(app);

    // Completed Plan preview also collapses to `▸ Plan` and switches via Tab / click / Esc.
    let completed = completed_plan_and_replan_task(&root);
    let origin = Some(TaskCardDialogOwner {
        scope: TaskDetailHitScope::Dashboard,
        selection: TaskCardSelection::Recent(completed.metadata.id),
    });
    let mut preview_app = test_app(root.clone());
    preview_app.runtime_tx = Some(app_tx.clone());
    preview_app.recent_tasks = vec![completed.clone()];
    preview_app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: "## Preview TL;DR\nCompleted step visual.\n".into(),
            images: Vec::new(),
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));
    preview_app.show_step_preview(CompletionResultDialog::for_step(
        &completed,
        "plan",
        completed.metadata.latest_step_execution("plan"),
        origin,
    ));
    render_to_buffer(&mut preview_app, 130, 36);
    let vis_btn = preview_app
        .layout
        .completion_result_button_hits
        .iter()
        .find(|b| b.button == CompletionResultDialogButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut preview_app, vis_btn, &app_tx, &log_tx);
    pump_until_visual_finished(&mut preview_app, &app_tx, &mut app_rx).await;
    let preview_ready = render_to_text(&mut preview_app, 130, 36);
    assert!(
        preview_ready.contains("▾ Visual Summary"),
        "{preview_ready}"
    );
    assert!(preview_ready.contains("▸ Plan"), "{preview_ready}");
    assert!(preview_ready.contains(" Tab plan "), "{preview_ready}");
    assert!(preview_app.layout.completion_result_button_hits.is_empty());

    // Tab switches to expanded Plan preview, Tab again switches back, Esc dismisses.
    preview_app
        .handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    render_to_buffer(&mut preview_app, 130, 36);
    assert!(!preview_app.layout.completion_result_button_hits.is_empty());
    preview_app
        .handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    render_to_buffer(&mut preview_app, 130, 36);
    assert!(preview_app.layout.completion_result_button_hits.is_empty());
    preview_app
        .handle_completion_result_dialog_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(preview_app.pending_completion_result_dialog().is_none());
}

#[tokio::test]
async fn plan_visual_captions_below_images_side_by_side_widths_kitty_and_selection() {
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

    // Three consecutive standalone images with distinct heights + one separated image after prose.
    let img1 = png_bytes(160, 64, [30, 140, 220, 255]); // shorter
    let img2 = png_bytes(160, 128, [220, 80, 40, 255]); // taller
    let img3 = png_bytes(160, 96, [40, 190, 90, 255]); // medium
    let img4 = png_bytes(96, 64, [180, 60, 200, 255]); // separated by heading/prose
    let d1 = crate::hashing::sha256_hex(&img1);
    let d2 = crate::hashing::sha256_hex(&img2);
    let d3 = crate::hashing::sha256_hex(&img3);
    let markdown = "## Overview\nIntro line.\n\n\
        ![Alpha Architecture](images/alpha.png)\n\n\
        ![Beta Pipeline](images/beta.png)\n\n\
        ![Gamma State](images/gamma.png)\n\n\
        ## Separate Section\nProse separating images.\n\n\
        ![Delta Separate](images/delta.png)\n"
        .to_owned();

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(app_tx.clone());
    app.recent_tasks = vec![run.clone()];
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Success {
            markdown: markdown.clone(),
            images: vec![
                ("alpha.png".into(), img1),
                ("beta.png".into(), img2),
                ("gamma.png".into(), img3),
                ("delta.png".into(), img4),
            ],
            progress_line: None,
            delay: Duration::ZERO,
        },
    })));

    render_to_buffer(&mut app, 160, 44);
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;

    // 1. Wide terminal (160x44): dialog widens past 102/116 up to 90% width (144) and packs
    // 3 consecutive diagrams side-by-side with clean captions on the exact same row below images.
    app.images.mode = ModelImages::Blocks;
    app.icon_mode = IconMode::Unicode;
    pump_model_images(&mut app, &app_tx, &mut app_rx, 160, 44, 4).await;
    let wide_buf = render_to_buffer(&mut app, 160, 44);
    let wide_text = buffer_to_text(&wide_buf);
    let wide_dialog = app
        .user_question_state
        .as_ref()
        .unwrap()
        .plan_reading
        .visual_hit
        .as_ref()
        .unwrap()
        .dialog_area;
    assert!(
        wide_dialog.width > 116,
        "wide terminal with side-by-side diagrams should widen beyond 116 cols, got {}",
        wide_dialog.width
    );
    assert!(
        !wide_text.contains("[image: Alpha Architecture]"),
        "Blocks mode must suppress [image: ...] wrapper above standalone images:\n{wide_text}"
    );
    let (ax, ay) = text_position(&wide_buf, "Alpha Architecture").expect("Alpha caption");
    let (bx, by) = text_position(&wide_buf, "Beta Pipeline").expect("Beta caption");
    let (gx, gy) = text_position(&wide_buf, "Gamma State").expect("Gamma caption");
    assert_eq!(
        ay, by,
        "Alpha and Beta captions must share the same row:\n{wide_text}"
    );
    assert_eq!(
        by, gy,
        "Beta and Gamma captions must share the same row:\n{wide_text}"
    );
    assert!(
        ax < bx && bx < gx,
        "3-across captions must be ordered left-to-right: {ax} < {bx} < {gx}"
    );

    // Bottom alignment: image pixels appear on row `ay - 1` directly above ALL 3 captions,
    // and shorter Alpha starts on a lower row (larger y) than taller Beta!
    assert_eq!(
        wide_buf[(ax, ay - 1)].symbol(),
        "▀",
        "Alpha image must touch caption baseline"
    );
    assert_eq!(
        wide_buf[(bx, by - 1)].symbol(),
        "▀",
        "Beta image must touch caption baseline"
    );
    assert_eq!(
        wide_buf[(gx, gy - 1)].symbol(),
        "▀",
        "Gamma image must touch caption baseline"
    );
    let alpha_top = (0..ay)
        .find(|&y| wide_buf[(ax, y)].symbol() == "▀")
        .unwrap();
    let beta_top = (0..by)
        .find(|&y| wide_buf[(bx, y)].symbol() == "▀")
        .unwrap();
    assert!(
        alpha_top > beta_top,
        "shorter Alpha (top={alpha_top}) must bottom-align below taller Beta (top={beta_top})"
    );

    // Non-consecutive Delta stays below "Separate Section", never hoisted into the 3-up row.
    let (_, sep_y) = text_position(&wide_buf, "Separate Section").expect("Separate Section");
    let (_, dy) = text_position(&wide_buf, "Delta Separate").expect("Delta caption");
    assert!(
        dy > sep_y && sep_y > ay,
        "non-consecutive image must stay in its own section"
    );

    // Clicking each caption opens its exact content-addressed PNG, and keys `1`/`2`/`3` match L->R order.
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
    for (cx, cy, expected_digest) in [(ax, ay, &d1), (bx, by, &d2), (gx, gy, &d3)] {
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Down(MouseButton::Left), cx, cy),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        app.handle_mouse_event_with_channels(
            mouse(MouseEventKind::Up(MouseButton::Left), cx, cy),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let req = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            matches!(req, ViewerRequest::Registered(ref p) if p.as_str().contains(expected_digest)),
            "clicking caption at ({cx},{cy}) should open {expected_digest}, got {req:?}"
        );
    }
    for (ch, expected_digest) in [('1', &d1), ('2', &d2), ('3', &d3)] {
        app.handle_user_question_key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &app_tx,
            &log_tx,
        )
        .unwrap();
        let req = viewer_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            matches!(req, ViewerRequest::Registered(ref p) if p.as_str().contains(expected_digest)),
            "key {ch} should open {expected_digest}, got {req:?}"
        );
    }

    // 2. Medium terminal (88x44 -> inner ~75 cols, 66..100): 2 + 1 layout.
    let med_buf = render_to_buffer(&mut app, 88, 44);
    let med_text = buffer_to_text(&med_buf);
    let (max_x, may_y) = text_position(&med_buf, "Alpha Architecture").expect("med Alpha");
    let (mbx_x, mby_y) = text_position(&med_buf, "Beta Pipeline").expect("med Beta");
    let (mgx_x, mgy_y) = text_position(&med_buf, "Gamma State").expect("med Gamma");
    assert_eq!(
        may_y, mby_y,
        "medium width must pack first 2 side-by-side:\n{med_text}"
    );
    assert!(max_x < mbx_x);
    assert!(
        mgy_y > may_y && mgx_x == max_x,
        "3rd image wraps to next row at left edge:\n{med_text}"
    );

    // 3. Narrow terminal (64x44 -> inner < 66 cols): 1-column vertical stack.
    let narrow_buf = render_to_buffer(&mut app, 64, 44);
    let narrow_text = buffer_to_text(&narrow_buf);
    let (nax, nay) = text_position(&narrow_buf, "Alpha Architecture").expect("narrow Alpha");
    let (nbx, nby) = text_position(&narrow_buf, "Beta Pipeline").expect("narrow Beta");
    let (ngx, ngy) = text_position(&narrow_buf, "Gamma State").expect("narrow Gamma");
    assert_eq!(
        nax, nbx,
        "narrow width must stack in 1 column:\n{narrow_text}"
    );
    assert_eq!(
        nbx, ngx,
        "narrow width must stack in 1 column:\n{narrow_text}"
    );
    assert!(
        nay < nby && nby < ngy,
        "1-column vertical stack preserves order:\n{narrow_text}"
    );

    // 4. Text selection: Ctrl+A copies verbatim Markdown; partial drag copies prose + captions.
    render_to_buffer(&mut app, 160, 44);
    let (_, body, _, _, _) = app
        .active_dialog_body_model()
        .expect("visual summary body model");
    let (all_start, all_end) = body.select_all_positions().unwrap();
    let copied_all = body
        .selected_text(crate::tui::SelectableTextRange {
            anchor: all_start,
            focus: all_end,
        })
        .unwrap();
    assert_eq!(copied_all.trim(), markdown.trim());
    let intro_row = body
        .rows
        .iter()
        .position(|r| r.text.contains("Intro line."))
        .unwrap();
    let cap_row = body
        .rows
        .iter()
        .position(|r| r.text.contains("Alpha Architecture"))
        .unwrap();
    let partial = body
        .selected_text(crate::tui::SelectableTextRange {
            anchor: crate::tui::SelectableTextPosition {
                row: intro_row,
                column: 0,
            },
            focus: crate::tui::SelectableTextPosition {
                row: cap_row,
                column: body.rows[cap_row].display_width,
            },
        })
        .unwrap();
    assert!(partial.contains("Intro line."), "{partial:?}");
    assert!(partial.contains("Alpha Architecture"), "{partial:?}");
    assert!(partial.contains("Beta Pipeline"), "{partial:?}");
    assert!(!partial.contains('▀'), "{partial:?}");

    // 5. Kitty native graphics mode with 3 side-by-side images: distinct non-overlapping
    // placements + delete sequences on resize (3-col -> 1-col), Tab collapse, and Esc dismiss.
    app.images.mode = ModelImages::Auto;
    app.images.native = Some(Protocol::Kitty);
    app.images.invalidate();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let kitty_buf = loop {
        let buf = render_without_flushing_cleanup(&mut app, 160, 44);
        let placements = (0..buf.area.height)
            .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
            .filter(|&(x, y)| buf[(x, y)].symbol().contains("\x1b_Ga=T"))
            .count();
        if placements >= 4 {
            break buf;
        }
        let msg = tokio::time::timeout_at(deadline, app_rx.recv())
            .await
            .expect("timed out waiting for Kitty placements")
            .expect("channel closed");
        app.handle_tui_message_with_sender(msg, &app_tx);
    };
    let mut kitty_coords = Vec::new();
    for y in 0..kitty_buf.area.height {
        for x in 0..kitty_buf.area.width {
            if kitty_buf[(x, y)].symbol().contains("\x1b_Ga=T") {
                kitty_coords.push((x, y));
            }
        }
    }
    assert!(
        kitty_coords.len() >= 3,
        "expected >= 3 distinct Kitty placements, got {kitty_coords:?}"
    );
    let distinct_xs: std::collections::BTreeSet<u16> =
        kitty_coords.iter().map(|(x, _)| *x).collect();
    assert!(
        distinct_xs.len() >= 3,
        "3-up side-by-side Kitty placements must have 3 distinct x origins: {kitty_coords:?}"
    );
    let _ = app.images.take_kitty_cleanup();

    // Resizing from 160 -> 64 changes column count and emits Kitty delete sequences.
    render_without_flushing_cleanup(&mut app, 64, 44);
    let resize_cleanup = app.images.take_kitty_cleanup();
    assert!(
        resize_cleanup.contains("\x1b_Ga=d,d=I,i="),
        "resizing side-by-side Kitty diagrams must emit delete: {resize_cleanup:?}"
    );

    // Repaint at 160x44, then Tab collapses Visual Summary -> emits Kitty delete.
    render_without_flushing_cleanup(&mut app, 160, 44);
    let _ = app.images.take_kitty_cleanup();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_without_flushing_cleanup(&mut app, 160, 44);
    let tab_cleanup = app.images.take_kitty_cleanup();
    assert!(
        tab_cleanup.contains("\x1b_Ga=d,d=I,i="),
        "Tab collapse must emit Kitty delete: {tab_cleanup:?}"
    );

    // Tab back to Visual Summary, repaint, then Esc dismisses -> emits Kitty delete.
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_without_flushing_cleanup(&mut app, 160, 44);
    let _ = app.images.take_kitty_cleanup();
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_without_flushing_cleanup(&mut app, 160, 44);
    let esc_cleanup = app.images.take_kitty_cleanup();
    assert!(
        esc_cleanup.contains("\x1b_Ga=d,d=I,i="),
        "Esc dismiss must emit Kitty delete: {esc_cleanup:?}"
    );
}

#[tokio::test]
async fn plan_visual_ready_during_reject_feedback_and_compact_failure_tab_return() {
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
            markdown: "## TL;DR\nReady summary.\n".into(),
            images: Vec::new(),
            progress_line: None,
            delay: Duration::from_millis(60),
        },
    })));

    // 1. Start Visual Summary (`Loading`), then enter Reject feedback before it completes.
    render_to_buffer(&mut app, 130, 38);
    let visual_btn = app
        .layout
        .approval_button_hits
        .iter()
        .find(|b| b.button == ApprovalButton::VisualSummary)
        .unwrap()
        .area;
    click_rect(&mut app, visual_btn, &app_tx, &log_tx);
    render_to_buffer(&mut app, 130, 38);
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.plan_approval_feedback.is_some());

    // When Visual Summary completes `Ready`, Plan + Reject feedback editor must stay
    // visible and focused instead of collapsing Plan or hijacking keystrokes.
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    let feedback_text = render_to_text(&mut app, 130, 38);
    assert!(
        feedback_text.contains("▸ Visual Summary"),
        "ready summary should collapse to 1-row bar while editing Reject feedback:\n{feedback_text}"
    );
    assert!(
        feedback_text.contains("Reject feedback"),
        "Reject feedback editor must remain visible:\n{feedback_text}"
    );
    let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
    assert!(!reading.plan_collapsed);
    assert!(!reading.focus_visual);
    assert!(!reading.visual_expanded);
    // Typing 'o' appends to Reject feedback instead of being swallowed by Visual Summary.
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert_eq!(
        app.plan_approval_feedback
            .as_ref()
            .unwrap()
            .edit
            .trimmed_text(),
        "o"
    );
    app.plan_approval_feedback = None;

    // 2. On a short viewport (`cap < 3`, `visual_compact == true`), a Failed Visual Summary
    // shows `Tab plan` and pressing `Tab` returns cleanly to the Plan dialog.
    app.plan_visual_adapters = Some(fake_adapters(Arc::new(FakePlanVisualAdapter {
        calls: Arc::new(AtomicUsize::new(0)),
        mode: FakePlanVisualMode::Fail("synthetic failure".into()),
    })));
    app.trigger_plan_visual_summary(false, true);
    pump_until_visual_finished(&mut app, &app_tx, &mut app_rx).await;
    let compact_fail = render_to_text(&mut app, 70, 9);
    assert!(compact_fail.contains("synthetic failure"), "{compact_fail}");
    {
        let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
        assert!(
            reading.visual_compact,
            "expected compact failure view at height 9"
        );
        assert!(reading.focus_visual);
        assert!(!reading.plan_collapsed);
    }
    app.handle_user_question_key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    render_to_buffer(&mut app, 70, 9);
    let reading = &app.user_question_state.as_ref().unwrap().plan_reading;
    assert!(
        !reading.visual_expanded,
        "Tab must return from compact Failed Visual Summary back to Plan"
    );
    assert!(app.layout.approval_body_hit.is_some());
}
