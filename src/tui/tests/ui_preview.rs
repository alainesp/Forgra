use super::*;
use crate::harness_adapters::{
    HarnessAdapter, HarnessAdapterMap, HarnessOutput, HarnessRequest, HarnessResponse,
    HarnessStreamEvent,
};
use crate::ui_preview_store::{
    UiPreviewChangeRecord, UiPreviewImageAsset, UiPreviewImageSlot, UiPreviewRecord,
    UiPreviewSourceSpec, UiPreviewUsageSummary,
};
use crate::ui_preview_types::{UiCaptureKind, UiChangeSource};
use crate::workflows::types::{HarnessKind, HarnessRole, ImplementationResult, StepArtifactFormat};
use async_trait::async_trait;
use ratatui::buffer::Buffer;
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use uuid::Uuid;

fn test_png_bytes() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 140, 220, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

fn persist_test_image(base: &Utf8Path, preview_id: Uuid) -> UiPreviewImageAsset {
    let bytes = test_png_bytes();
    let digest = crate::hashing::sha256_hex(&bytes);
    let filename = format!("{digest}.png");
    let dir = crate::ui_preview_store::preview_images_dir(base, preview_id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(&filename), &bytes).unwrap();
    UiPreviewImageAsset {
        filename,
        digest,
        extension: "png".into(),
        width: 4,
        height: 4,
        size: bytes.len() as u64,
        previewable: true,
        capture_kind: UiCaptureKind::Screenshot,
        note: Some("Desktop 1280x720".into()),
        original_relative_path: "01-before.png".into(),
    }
}

fn preview_record(repo_root: &Utf8Path) -> UiPreviewRecord {
    let id = Uuid::new_v4();
    let before = persist_test_image(repo_root, id);
    let mut after = before.clone();
    after.capture_kind = UiCaptureKind::Mockup;
    after.original_relative_path = "01-after.png".into();
    UiPreviewRecord {
        version: 1,
        id,
        created_at: OffsetDateTime::now_utc(),
        cache_key: "test-cache-key".into(),
        source: UiPreviewSourceSpec::CurrentChanges {
            repo_root: repo_root.to_owned(),
            custom_instructions: None,
        },
        title: "UI Preview: Current".into(),
        target_label: "Current".into(),
        changed_files: vec!["src/ui.rs".into()],
        summary: "Header gains a button.".into(),
        changes: vec![UiPreviewChangeRecord {
            title: "New header button".into(),
            description: "Adds a Preview button to the header.".into(),
            sources: vec![UiChangeSource {
                path: "src/ui.rs".into(),
                start_line: 3,
                end_line: Some(5),
            }],
            before: UiPreviewImageSlot::Available(before),
            after: UiPreviewImageSlot::Available(after),
        }],
        usage: UiPreviewUsageSummary {
            harness: HarnessKind::Codex,
            requested_model: Some("gpt-test".into()),
            confirmed_model: Some("gpt-test".into()),
            requested_effort: Some("medium".into()),
            confirmed_effort: Some("medium".into()),
            input_tokens: Some(10),
            output_tokens: Some(20),
            cached_input_tokens: None,
            cost_usd: Some(0.01),
            elapsed_ms: 42,
        },
        warnings: vec![],
        diff_digest: "digest".into(),
        prompt_hash: "prompt".into(),
        role_fingerprint: "role".into(),
    }
}

fn test_run_profile() -> UiPreviewRunProfile {
    UiPreviewRunProfile {
        harness: HarnessKind::Codex,
        model: Some("gpt-test".into()),
        effort: Some("medium".into()),
    }
}

fn ui_preview_panel_top_row(buffer: &Buffer) -> (u16, String) {
    (0..buffer.area.height)
        .find_map(|y| {
            let row = buffer_row_text(buffer, y, 0, buffer.area.width);
            (row.contains('┌') && row.contains("UI Preview")).then_some((y, row))
        })
        .expect("UI Preview panel top border row")
}

fn ui_preview_panel_bottom_row(buffer: &Buffer) -> (u16, String) {
    let (top_y, _) = ui_preview_panel_top_row(buffer);
    let left = text_position_in_row(buffer, "┌", top_y)
        .expect("UI Preview panel left border column")
        .0;
    let right = text_position_in_row(buffer, "┐", top_y)
        .expect("UI Preview panel right border column")
        .0;
    (0..buffer.area.height)
        .find_map(|y| {
            let row = buffer_row_text(buffer, y, 0, buffer.area.width);
            let at_left = text_position_in_row(buffer, "└", y).is_some_and(|(x, _)| x == left);
            let at_right = text_position_in_row(buffer, "┘", y).is_some_and(|(x, _)| x == right);
            (at_left && at_right).then_some((y, row))
        })
        .expect("UI Preview panel bottom border row")
}

fn install_ready_preview(app: &mut TuiApp, record: UiPreviewRecord) -> u64 {
    let profile = UiPreviewRunProfile {
        harness: record.usage.harness,
        model: record
            .usage
            .confirmed_model
            .clone()
            .or_else(|| record.usage.requested_model.clone()),
        effort: record
            .usage
            .confirmed_effort
            .clone()
            .or_else(|| record.usage.requested_effort.clone()),
    };
    let mut tab = UiPreviewTab::new(record.id, record.source.clone(), None, profile);
    tab.status = UiPreviewTabStatus::Ready(std::sync::Arc::new(record));
    app.push_tab(MainTabKind::UiPreview(Box::new(tab)))
}

#[test]
fn ui_preview_tab_renders_master_detail_zooms_opens_source_and_viewer_without_io() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/ui.rs"),
        "line one\nline two\nline three\nline four\nline five\n",
    )
    .unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let record = preview_record(&root);
    let tab_id = install_ready_preview(&mut app, record);

    let _guard = super::super::guarded_fs::forbid_io();
    let wide = render_to_text(&mut app, 140, 40);
    assert!(wide.contains("New header button"), "{wide}");
    assert!(wide.contains("Before"), "{wide}");
    assert!(wide.contains("After"), "{wide}");
    assert!(wide.contains("src/ui.rs:3-5"), "{wide}");
    let narrow = render_to_buffer(&mut app, 50, 24);
    assert!(text_position(&narrow, "New header button").is_some());
    // ASCII + Labels modes render cleanly without disk I/O.
    app.icon_mode = IconMode::Ascii;
    app.images.mode = ModelImages::Labels;
    let labels = render_to_text(&mut app, 140, 40);
    assert!(labels.contains("[ Open image in viewer ]"), "{labels}");
    assert!(labels.contains("[IMG]"), "{labels}");
    drop(_guard);

    // Pressing `b` / `a` routes through the shared image viewer (`test_viewer`).
    let (viewer_tx, viewer_rx) = std::sync::mpsc::channel();
    app.images.test_viewer = Some(viewer_tx);
    let (tx, _rx) = mpsc::unbounded_channel();
    app.handle_ui_preview_tab_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE), &tx);
    let launched = viewer_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(matches!(
        launched,
        super::super::markdown::navigation::Request::Registered(_)
    ));

    // Zoom cycles SideBySide -> BeforeOnly -> AfterOnly -> SideBySide.
    app.handle_ui_preview_tab_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE), &tx);
    let zoom = match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
        MainTabKind::UiPreview(tab) => tab.zoom,
        _ => panic!("expected UI preview tab"),
    };
    assert_eq!(zoom, UiPreviewZoom::BeforeOnly);

    // Tab to Sources and press Enter -> opens FileTab at line with link_origin.
    app.handle_ui_preview_tab_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &tx);
    app.handle_ui_preview_tab_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx);
    let active = app.active_tab_id().unwrap();
    assert_ne!(active, tab_id);
    match &app.tabs[app.tab_index_by_id(active).unwrap()].kind {
        MainTabKind::File(file) => {
            assert_eq!(file.link_origin, Some(tab_id));
            assert!(file.scroll > 0, "source scroll {}", file.scroll);
        }
        _ => panic!("expected file tab"),
    }
}

#[test]
fn ui_preview_picker_supports_paste_and_slash_rejects_image_attachments() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.skip_onboarding();
    assert!(crate::tui::slash_command_rejects_image_attachments(
        "/preview-ui-changes"
    ));
    let matches = crate::tui::slash_command_matches("/preview", &[]);
    assert!(matches.iter().any(|c| c.name == "/preview-ui-changes"));

    app.open_ui_preview_picker();
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_text(&mut app, 120, 40);
    assert!(buffer.contains("Preview current changes"), "{buffer}");
    assert!(buffer.contains("Preview against a base branch"), "{buffer}");
    assert!(buffer.contains("Custom preview instructions"), "{buffer}");
    drop(_guard);

    // Navigate to Commit page and verify paste filters the commit query.
    let (tx, _rx) = mpsc::unbounded_channel();
    app.ui_preview_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx)
        .unwrap();
    app.ui_preview_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &tx)
        .unwrap();
    app.ui_preview_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &tx)
        .unwrap();
    app.handle_paste("deadbeef\n").unwrap();
    let _guard = super::super::guarded_fs::forbid_io();
    let commit_view = render_to_text(&mut app, 120, 40);
    assert!(commit_view.contains("Commit deadbeef"), "{commit_view}");
    drop(_guard);

    // clear_transient_overlays closes ui_preview_picker.
    app.clear_transient_overlays();
    assert!(app.ui_preview_picker.is_none());
}

#[test]
fn ui_preview_mouse_wheel_does_not_steal_side_panel_scrolling() {
    let (_temp, root) = temp_root();
    fs::write(root.join("a.txt"), "a").unwrap();
    fs::write(root.join("b.txt"), "b").unwrap();
    fs::write(root.join("c.txt"), "c").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    app.active_side_panel = SidePanel::Explorer;
    app.side_panel_override = Some(true);
    app.explorer.replace_rows(vec![
        ExplorerRow {
            path: root.join("a.txt"),
            name: "a.txt".into(),
            depth: 1,
            is_dir: false,
            expanded: false,
        },
        ExplorerRow {
            path: root.join("b.txt"),
            name: "b.txt".into(),
            depth: 1,
            is_dir: false,
            expanded: false,
        },
        ExplorerRow {
            path: root.join("c.txt"),
            name: "c.txt".into(),
            depth: 1,
            is_dir: false,
            expanded: false,
        },
    ]);
    assert_eq!(app.explorer.rows.len(), 3);
    let mut record = preview_record(&root);
    let second = record.changes[0].clone();
    record.changes.push(second);
    let tab_id = install_ready_preview(&mut app, record);
    let _ = render_to_buffer(&mut app, 140, 40);
    let side = app.layout.side_panel.expect("side panel visible");
    let before_explorer = app.explorer.selected;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: side.x + 1,
        row: side.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    // Side panel scrolled, UiPreview tab selection stayed at 0.
    assert_ne!(app.explorer.selected, before_explorer);
    let selected_change = match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
        MainTabKind::UiPreview(tab) => tab.selected_change,
        _ => panic!("expected UI preview tab"),
    };
    assert_eq!(selected_change, 0);
}

#[test]
fn ui_preview_completion_dialog_renders_cleanly_at_narrow_width() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    app.skip_onboarding();
    let dialog = |changed_files: Vec<String>| CompletionResultDialog {
        fix_approval: None,
        fix_origin: None,
        history: None,
        task_id: Uuid::new_v4(),
        step_id: "implement".into(),
        title: "Implement".into(),
        difficulty: None,
        execution: Some(1),
        origin: Some(TaskCardDialogOwner {
            scope: TaskDetailHitScope::Dashboard,
            selection: TaskCardSelection::Recent(Uuid::new_v4()),
        }),
        preview_available: true,
        ui_preview_summary: None,
        result: CompletionResult::Implementation(
            ImplementationResult {
                summary: "s".into(),
                validation_summary: "v".into(),
                changed_files,
                file_line_stats: None,
                patch_artifact: None,
            },
            ImplementationPresentation::Cumulative,
        ),
        plan_reading: PlanReading::default(),
        body_scroll: 0,
    };
    let eligible = dialog(vec!["src/ui.rs".into()]);
    assert!(eligible.supports_preview_ui());
    assert!(
        eligible
            .buttons()
            .contains(&CompletionResultDialogButton::PreviewUi)
    );
    let empty = dialog(vec![]);
    assert!(!empty.supports_preview_ui());

    // Render eligible 3-button completion dialog on a very narrow terminal;
    // all 3 buttons must stay inside the dialog border without panicking.
    app.show_step_preview(eligible);
    let _guard = super::super::guarded_fs::forbid_io();
    let narrow = render_to_text(&mut app, 36, 20);
    assert!(narrow.contains("Preview"), "{narrow}");
    assert!(narrow.contains("Close"), "{narrow}");
    drop(_guard);
}

#[test]
fn ui_preview_approval_dialog_restores_on_tab_close_and_keeps_dialog_when_non_owning() {
    let (_temp, root) = temp_git_root();
    let run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    app.recent_tasks = vec![run.clone()];
    app.refresh_tasks();

    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    let buf = render_to_buffer(&mut app, 120, 40);
    let (col, row) = text_position(&buf, "[ Preview UI ]")
        .expect("[ Preview UI ] button must render on implement approval dialog");

    // Non-owning TUI must NOT dismiss the approval dialog when Preview UI is refused.
    let saved_owner = app.workspace_owner.take();
    app.handle_mouse_event_with_channels(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col + 1,
            row,
            modifiers: KeyModifiers::NONE,
        },
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(
        app.pending_user_question_dialog().is_some(),
        "approval dialog must stay open when preview launch is rejected"
    );

    // Owning TUI opens UiPreview tab, dismisses dialog, and restores it on tab close.
    app.workspace_owner = saved_owner;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _enter = runtime.enter();
    app.handle_mouse_event_with_channels(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col + 1,
            row,
            modifiers: KeyModifiers::NONE,
        },
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_user_question_dialog().is_none());
    let preview_tab_id = app.active_tab_id().unwrap();
    assert!(matches!(
        app.tab_by_id(preview_tab_id).map(|t| &t.kind),
        Some(MainTabKind::UiPreview(_))
    ));
    app.close_tab_by_id(preview_tab_id);
    assert!(
        app.pending_user_question_dialog().is_some(),
        "closing the UI preview tab must restore the originating approval dialog"
    );
}

#[test]
fn ui_preview_workspace_state_persists_ready_only_and_restores_async() {
    let (_temp, root) = temp_root();
    let record = preview_record(&root);
    crate::ui_preview_store::save_preview(&root, &record).unwrap();

    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let ready_tab_id = install_ready_preview(&mut app, record.clone());
    // Loading tab should NOT be persisted.
    let loading_tab = UiPreviewTab::new(
        Uuid::new_v4(),
        record.source.clone(),
        None,
        test_run_profile(),
    );
    app.push_tab(MainTabKind::UiPreview(Box::new(loading_tab)));
    app.activate_tab_by_id(ready_tab_id);
    app.persist_tui_state();

    // Restore in a read-only (non-owning) TUI and verify async hydration works.
    let mut restored = TuiApp::new(root).unwrap();
    restored.skip_onboarding();
    restored.workspace_owner = None;
    let restoring_tabs: Vec<u64> = restored
        .tabs
        .iter()
        .filter_map(|tab| match &tab.kind {
            MainTabKind::UiPreview(p) if matches!(p.status, UiPreviewTabStatus::Restoring) => {
                Some(tab.id)
            }
            _ => None,
        })
        .collect();
    assert_eq!(restoring_tabs.len(), 1, "only Ready tab should persist");

    let (tx, mut rx) = mpsc::unbounded_channel();
    restored.start_restored_ui_previews(&tx);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let msg = runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), rx.recv()).await })
        .unwrap()
        .unwrap();
    restored.handle_tui_message(msg);
    let tab = restored.tab_by_id(restoring_tabs[0]).unwrap();
    match &tab.kind {
        MainTabKind::UiPreview(preview) => {
            assert_eq!(preview.record().unwrap().id, record.id);
        }
        _ => panic!("expected restored UI preview tab"),
    }
}

struct FakeUiPreviewAdapter {
    calls: Arc<AtomicUsize>,
    write_images: bool,
    stream_forever: bool,
    expected_timeout: Duration,
}

#[async_trait]
impl HarnessAdapter for FakeUiPreviewAdapter {
    async fn execute(&self, request: HarnessRequest) -> anyhow::Result<HarnessResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.harness_role, Some(HarnessRole::UiPreview));
        assert!(request.execution.workspace.verified_implementation);
        assert_eq!(request.mode, StepMode::Mutating);
        assert_eq!(request.permission, PermissionPosture::WorkspaceWrite);
        assert_eq!(
            request.execution.idle_recovery.policy,
            crate::harness_adapters::HarnessIdleRecoveryPolicy::default()
        );
        assert_eq!(
            request.execution.idle_recovery.policy.idle_timeout,
            Duration::from_secs(600)
        );
        assert_eq!(request.execution.idle_recovery.policy.max_recoveries, 1);
        assert_eq!(request.timeout, self.expected_timeout);
        if self.stream_forever {
            let sender = request.execution.output.event_sender.clone();
            loop {
                if request.execution.control.cancellation_token.is_cancelled() {
                    anyhow::bail!("cancelled");
                }
                if let Some(tx) = &sender {
                    let _ = tx.send(HarnessStreamEvent::Stdout {
                        step_id: request.step_id.clone(),
                        chunk: "still working...\n".into(),
                    });
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        if self.write_images {
            let output_dir = request
                .execution
                .workspace
                .extra_writable_roots
                .first()
                .expect("output_dir")
                .clone();
            fs::write(output_dir.join("01-before.png"), test_png_bytes())?;
            fs::write(output_dir.join("01-after.png"), test_png_bytes())?;
        }
        Ok(HarnessResponse {
            stdout: String::new(),
            stderr: String::new(),
            final_prompt: None,
            output: Some(HarnessOutput::Json(json!({
                "summary": "Updated button style.",
                "changes": [{
                    "title": "Primary button color",
                    "description": "Button accent changed to blue.",
                    "sources": [{"path": "ui.txt", "start_line": 1, "end_line": 1}],
                    "before_image": {
                        "path": "01-before.png",
                        "capture_kind": "screenshot",
                        "note": null
                    },
                    "after_image": {
                        "path": "01-after.png",
                        "capture_kind": "mockup",
                        "note": "rendered mockup"
                    }
                }]
            }))),
            usage: Default::default(),
            request_usage: vec![],
            user_question: None,
            actual_invocation: None,
        })
    }
}

#[test]
fn ui_preview_runner_end_to_end_caches_reuses_cleans_worktrees_and_enforces_timeout() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        &json!({
            "harness_profiles": {
                "preview": {"harness": "antigravity", "model": "test-model", "effort": "high"}
            },
            "roles": {"ui_preview": "preview"}
        })
        .to_string(),
    );
    fs::write(root.join("ui.txt"), "after change\n").unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(
        HarnessKind::Antigravity,
        Arc::new(FakeUiPreviewAdapter {
            calls: calls.clone(),
            write_images: true,
            stream_forever: false,
            expected_timeout: Duration::from_secs(30),
        }),
    );

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let source = UiPreviewSourceSpec::CurrentChanges {
        repo_root: root.clone(),
        custom_instructions: Some("focus on button".into()),
    };

    // First run executes adapter, ingests images, saves record, and cleans worktree.
    let first_id = Uuid::new_v4();
    let first = runtime.block_on(super::super::ui_preview::run_ui_preview_with_adapters(
        adapters.clone(),
        Duration::from_secs(30),
        root.clone(),
        first_id,
        source.clone(),
        false,
        BTreeSet::new(),
        CancellationToken::new(),
        tx.clone(),
    ));
    let first_record = match first {
        super::super::ui_preview::UiPreviewRunOutcome::Completed(record) => record,
        other => panic!(
            "expected Completed, got {}",
            match other {
                super::super::ui_preview::UiPreviewRunOutcome::Failed(m) => m,
                super::super::ui_preview::UiPreviewRunOutcome::TimedOut => "TimedOut".into(),
                super::super::ui_preview::UiPreviewRunOutcome::Cancelled => "Cancelled".into(),
                _ => unreachable!(),
            }
        ),
    };
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(first_record.changes.len(), 1);
    assert!(matches!(
        first_record.changes[0].before,
        UiPreviewImageSlot::Available(_)
    ));
    assert!(matches!(
        first_record.changes[0].after,
        UiPreviewImageSlot::Available(_)
    ));
    assert!(
        !crate::artifacts::ui_preview_dir(&root, first_id)
            .join("workspace")
            .exists(),
        "disposable workspace must be cleaned up on completion"
    );

    // Second run with same diff hits cache without invoking adapter again.
    let second = runtime.block_on(super::super::ui_preview::run_ui_preview_with_adapters(
        adapters.clone(),
        Duration::from_secs(30),
        root.clone(),
        Uuid::new_v4(),
        source.clone(),
        false,
        BTreeSet::new(),
        CancellationToken::new(),
        tx.clone(),
    ));
    let cached_record = match second {
        super::super::ui_preview::UiPreviewRunOutcome::Completed(record) => record,
        _ => panic!("expected cached Completed outcome"),
    };
    assert_eq!(cached_record.id, first_record.id);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "cache hit must skip adapter"
    );

    // Editing the file invalidates cache; verify bounded timeout fires even
    // while the adapter continuously emits stream events!
    fs::write(root.join("ui.txt"), "different change\n").unwrap();
    let mut slow_adapters = HarnessAdapterMap::new();
    slow_adapters.insert(
        HarnessKind::Antigravity,
        Arc::new(FakeUiPreviewAdapter {
            calls: calls.clone(),
            write_images: false,
            stream_forever: true,
            expected_timeout: Duration::from_millis(120),
        }),
    );
    let slow_id = Uuid::new_v4();
    let timed_out = runtime.block_on(super::super::ui_preview::run_ui_preview_with_adapters(
        slow_adapters,
        Duration::from_millis(120),
        root.clone(),
        slow_id,
        source,
        true,
        BTreeSet::new(),
        CancellationToken::new(),
        tx,
    ));
    assert!(matches!(
        timed_out,
        super::super::ui_preview::UiPreviewRunOutcome::TimedOut
    ));
    assert!(
        !crate::artifacts::ui_preview_dir(&root, slow_id)
            .join("workspace")
            .exists(),
        "disposable workspace must be cleaned up on timeout"
    );
}

#[test]
fn ui_preview_role_policies_allow_writable_execution_across_harnesses() {
    assert!(crate::acp::claude::writable_role(HarnessRole::UiPreview));
    assert!(!crate::acp::copilot::restricted(HarnessRole::UiPreview));
    let mut execution = crate::harness_adapters::HarnessExecution::default();
    execution.workspace.verified_implementation = true;
    let req = HarnessRequest {
        harness: HarnessKind::Muse,
        harness_role: Some(HarnessRole::UiPreview),
        step_id: "tui_ui_preview".into(),
        skill: None,
        skill_source: None,
        prompt: "preview".into(),
        image_attachments: Vec::new(),
        cwd: Utf8PathBuf::from("."),
        output_schema: json!({}),
        output_format: StepArtifactFormat::Json,
        timeout: Duration::from_secs(60),
        mode: StepMode::Mutating,
        permission: PermissionPosture::WorkspaceWrite,
        options: crate::harness_adapters::HarnessOptions::default(),
        execution,
    };
    let policy = crate::muse::policy::Policy::resolve(&req, false).unwrap();
    assert!(policy.write);
    assert!(policy.shell);
    assert!(policy.trusted);
}

#[test]
fn ui_preview_tab_title_never_shows_target_label_for_any_source_or_state() {
    let (_temp, root) = temp_root();
    let sources: Vec<(UiPreviewSourceSpec, &str)> = vec![
        (
            UiPreviewSourceSpec::TaskStep {
                task_id: Uuid::new_v4(),
                step_id: "implement".into(),
                execution_sequence: Some(1),
                title_hint: "implement".into(),
            },
            "implement",
        ),
        (
            UiPreviewSourceSpec::CurrentChanges {
                repo_root: root.clone(),
                custom_instructions: None,
            },
            "Current",
        ),
        (
            UiPreviewSourceSpec::BaseBranch {
                repo_root: root.clone(),
                ref_name: "feature-x".into(),
                merge_base: "abc".into(),
            },
            "feature-x",
        ),
        (
            UiPreviewSourceSpec::Commit {
                repo_root: root.clone(),
                sha: "deadbeefcafe".into(),
            },
            "deadbee",
        ),
    ];
    for (source, forbidden) in sources {
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.skip_onboarding();
        let tab = UiPreviewTab::new(Uuid::new_v4(), source, None, test_run_profile());
        let tab_id = app.push_tab(MainTabKind::UiPreview(Box::new(tab)));
        assert_eq!(
            app.tab_by_id(tab_id).unwrap().title(),
            "UI Preview",
            "source leaked into tab title: {forbidden}"
        );
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 40);
        let (top_y, top) = ui_preview_panel_top_row(&buffer);
        let header = buffer_row_text(&buffer, top_y + 1, 0, buffer.area.width);
        assert!(top.contains("UI Preview"), "{top}");
        assert!(
            !top.contains(forbidden),
            "top border leaked {forbidden}: {top}"
        );
        assert!(
            !header.contains(forbidden),
            "header leaked {forbidden}: {header}"
        );
        assert!(!buffer_to_text(&buffer).contains(forbidden), "{forbidden}");
        drop(_guard);
    }

    // A legacy v1 record whose stored title embeds the step label still
    // renders with the plain title everywhere.
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let mut record = preview_record(&root);
    record.title = "UI Preview: implement".into();
    record.target_label = "implement".into();
    let tab_id = install_ready_preview(&mut app, record);
    assert_eq!(app.tab_by_id(tab_id).unwrap().title(), "UI Preview");
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    assert!(
        !buffer_to_text(&buffer).contains("implement"),
        "legacy record leaked its stored title"
    );
    drop(_guard);

    // The tab strip title is plain in every state.
    let source = UiPreviewSourceSpec::CurrentChanges {
        repo_root: root.clone(),
        custom_instructions: None,
    };
    let loading = UiPreviewTab::new(Uuid::new_v4(), source.clone(), None, test_run_profile());
    let restoring = UiPreviewTab::restoring(Uuid::new_v4(), source.clone());
    let mut failed = UiPreviewTab::restoring(Uuid::new_v4(), source.clone());
    failed.status = UiPreviewTabStatus::Failed {
        message: "boom".into(),
        profile: None,
        elapsed_ms: None,
    };
    let mut cancelled = UiPreviewTab::restoring(Uuid::new_v4(), source);
    cancelled.status = UiPreviewTabStatus::Cancelled {
        profile: None,
        elapsed_ms: None,
    };
    for tab in [loading, restoring, failed, cancelled] {
        let main_tab = MainTab::new(1, MainTabKind::UiPreview(Box::new(tab)));
        assert_eq!(main_tab.title(), "UI Preview");
    }
}

#[test]
fn ui_preview_ready_top_border_shows_model_cost_and_time() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/ui.rs"), "line\n").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let mut record = preview_record(&root);
    record.usage.elapsed_ms = 42_000;
    install_ready_preview(&mut app, record);

    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (top_y, top) = ui_preview_panel_top_row(&buffer);
    assert!(top.contains("UI Preview"), "{top}");
    assert!(top.contains("─ Codex / gpt-test / Medium ─"), "{top}");
    assert!(top.contains("$0.01 · 42s"), "{top}");
    assert!(top.contains("42s┐"), "{top}");
    let (cx, cy) = text_position_in_row(&buffer, "Codex / gpt-test", top_y)
        .expect("centered model on top border");
    assert_eq!(
        buffer[(cx, cy)].fg,
        app.palette.muted,
        "centered model must use muted style"
    );
    let (rx, ry) = text_position_in_row(&buffer, "$0.01", top_y).expect("cost on top border");
    assert_eq!(
        buffer[(rx, ry)].fg,
        app.palette.muted,
        "cost/time must use muted style"
    );
    // The single-row action bar sits on the last inner row, directly above
    // the panel bottom border.
    let (bottom_y, bottom) = ui_preview_panel_bottom_row(&buffer);
    assert!(bottom.contains('└') && bottom.contains('┘'), "{bottom}");
    let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
    assert!(bar.contains("[ Re-run ]"), "{bar}");
    assert!(bar.contains("[z: Side-by-side]"), "{bar}");
    assert!(
        bar.contains("[l] Sidebar  [r] Re-run  [b]/[a] Open image  Enter: source"),
        "{bar}"
    );
    let above = buffer_row_text(&buffer, top_y + 1, 0, buffer.area.width);
    assert!(!above.contains("[ Re-run ]"), "{above}");
    assert!(!above.contains("[z: Side-by-side]"), "{above}");
    assert!(above.contains("UI Changes (1)"), "{above}");
    assert!(!above.contains("1 UI change"), "{above}");
    let detail_x = text_position_in_row(&buffer, "┐", top_y + 1)
        .expect("sidebar corner")
        .0
        + 1;
    let panel_right = text_position_in_row(&buffer, "┐", top_y)
        .expect("panel right")
        .0;
    let detail_above = buffer_row_text(&buffer, top_y + 1, detail_x, panel_right - detail_x);
    assert!(
        detail_above.trim().is_empty(),
        "detail column above title must be blank: {detail_above:?}"
    );
    assert!(
        buffer_to_text(&buffer).contains("UI Changes (1)"),
        "sidebar count missing"
    );
    drop(_guard);

    app.icon_mode = IconMode::Ascii;
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let text = buffer_to_text(&buffer);
    assert!(text.contains("$0.01 | 42s"), "{text}");
    assert!(text.contains("Codex / gpt-test / Medium"), "{text}");
    drop(_guard);
}

#[test]
fn ui_preview_top_border_across_loading_failed_cancelled_and_restoring() {
    let (_temp, root) = temp_root();
    let source = UiPreviewSourceSpec::CurrentChanges {
        repo_root: root.clone(),
        custom_instructions: None,
    };
    let make_app = |tab: UiPreviewTab| {
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.skip_onboarding();
        app.push_tab(MainTabKind::UiPreview(Box::new(tab)));
        app
    };

    // Loading: live elapsed and the snapshotted profile on the border only.
    let mut loading = UiPreviewTab::new(Uuid::new_v4(), source.clone(), None, test_run_profile());
    if let UiPreviewTabStatus::Loading { started_at, .. } = &mut loading.status {
        *started_at = Instant::now() - Duration::from_secs(14);
    }
    let mut app = make_app(loading);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (top_y, top) = ui_preview_panel_top_row(&buffer);
    assert!(top.contains("─ Codex / gpt-test / Medium ─"), "{top}");
    assert!(top.contains("14s"), "{top}");
    let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
    let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
    assert!(bar.contains("[ Cancel ]"), "{bar}");
    assert!(bar.contains("[c]/[Esc] Cancel"), "{bar}");
    assert!(!bar.contains("[l] Sidebar"), "{bar}");
    assert!(!bar.contains("[ Re-run ]"), "{bar}");
    let header = buffer_row_text(&buffer, top_y + 1, 0, buffer.area.width);
    assert!(!header.contains("[ Cancel ]"), "{header}");
    let text = buffer_to_text(&buffer);
    assert!(text.contains("Preparing isolated worktrees…"), "{text}");
    assert!(
        text.contains("Images are captured in isolated before/after worktrees."),
        "{text}"
    );
    assert!(!text.contains("00:14"), "inline timer must be gone: {text}");
    assert!(
        !text.contains("UI Preview ·"),
        "duplicated profile line must be gone: {text}"
    );
    drop(_guard);

    // Failed after a run freezes the snapshotted profile and elapsed time.
    let mut failed = UiPreviewTab::new(Uuid::new_v4(), source.clone(), None, test_run_profile());
    failed.status = UiPreviewTabStatus::Failed {
        message: "render exploded".into(),
        profile: Some(test_run_profile()),
        elapsed_ms: Some(83_000),
    };
    let mut app = make_app(failed);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (top_y, top) = ui_preview_panel_top_row(&buffer);
    assert!(top.contains("Codex / gpt-test / Medium"), "{top}");
    assert!(top.contains("1m23s"), "{top}");
    let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
    let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
    assert!(bar.contains("[ Re-run ]"), "{bar}");
    assert!(bar.contains("[r] Re-run  [Esc] Close"), "{bar}");
    assert!(!bar.contains("[l] Sidebar"), "{bar}");
    assert!(!bar.contains("[z:"), "{bar}");
    let header = buffer_row_text(&buffer, top_y + 1, 0, buffer.area.width);
    assert!(!header.contains("[ Re-run ]"), "{header}");
    let failed_text = buffer_to_text(&buffer);
    assert!(failed_text.contains("render exploded"), "{failed_text}");
    assert!(
        failed_text.contains("Use [ Re-run ] below (or press r) to try again."),
        "{failed_text}"
    );
    assert!(
        !failed_text.contains("Use [ Re-run ] above (or press r) to try again."),
        "{failed_text}"
    );
    drop(_guard);

    // Cancelled after a run does the same.
    let mut cancelled = UiPreviewTab::new(Uuid::new_v4(), source.clone(), None, test_run_profile());
    cancelled.status = UiPreviewTabStatus::Cancelled {
        profile: Some(test_run_profile()),
        elapsed_ms: Some(42_000),
    };
    let mut app = make_app(cancelled);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (_top_y, top) = ui_preview_panel_top_row(&buffer);
    assert!(top.contains("Codex / gpt-test / Medium"), "{top}");
    assert!(top.contains("42s"), "{top}");
    let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
    let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
    assert!(bar.contains("[ Re-run ]"), "{bar}");
    assert!(bar.contains("[r] Re-run  [Esc] Close"), "{bar}");
    assert!(!bar.contains("[l] Sidebar"), "{bar}");
    assert!(!bar.contains("[z:"), "{bar}");
    assert!(buffer_to_text(&buffer).contains("Use [ Re-run ] below (or press r) to try again."));
    drop(_guard);

    // Restoring omits both border labels.
    let mut app = make_app(UiPreviewTab::restoring(Uuid::new_v4(), source.clone()));
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (_top_y, top) = ui_preview_panel_top_row(&buffer);
    assert!(top.contains("UI Preview"), "{top}");
    assert!(!top.contains("Codex"), "{top}");
    assert!(!top.contains("0s"), "{top}");
    assert!(!top.contains('$'), "{top}");
    let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
    let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
    assert!(bar.contains("[Esc] Close"), "{bar}");
    assert!(!bar.contains("[ Re-run ]"), "{bar}");
    assert!(!bar.contains("[ Cancel ]"), "{bar}");
    assert!(!bar.contains("[l] Sidebar"), "{bar}");
    assert!(buffer_to_text(&buffer).contains("Restoring preview…"));
    drop(_guard);

    // A restore-load failure also omits both.
    let mut failed = UiPreviewTab::restoring(Uuid::new_v4(), source);
    failed.status = UiPreviewTabStatus::Failed {
        message: "Saved UI preview is unavailable: missing".into(),
        profile: None,
        elapsed_ms: None,
    };
    let mut app = make_app(failed);
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (_top_y, top) = ui_preview_panel_top_row(&buffer);
    assert!(!top.contains("Codex"), "{top}");
    assert!(!top.contains("0s"), "{top}");
    let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
    let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
    assert!(bar.contains("[ Re-run ]"), "{bar}");
    assert!(bar.contains("[r] Re-run  [Esc] Close"), "{bar}");
    assert!(!bar.contains("[l] Sidebar"), "{bar}");
    let failed_text = buffer_to_text(&buffer);
    assert!(
        failed_text.contains("Saved UI preview is unavailable"),
        "{failed_text}"
    );
    assert!(
        failed_text.contains("Use [ Re-run ] below (or press r) to try again."),
        "{failed_text}"
    );
    drop(_guard);
}

#[test]
fn ui_preview_top_border_narrow_pane_step_down_preserves_title_and_time() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/ui.rs"), "line\n").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let mut record = preview_record(&root);
    record.usage.elapsed_ms = 42_000;
    install_ready_preview(&mut app, record);

    let _guard = super::super::guarded_fs::forbid_io();
    let mut prev_center = 4;
    let mut prev_right = 2;
    for width in [
        170u16, 150, 130, 110, 90, 75, 60, 50, 42, 36, 32, 28, 24, 20,
    ] {
        let buffer = render_to_buffer(&mut app, width, 30);
        let (_y, top) = ui_preview_panel_top_row(&buffer);
        assert!(
            top.contains("UI Preview"),
            "width {width}: title overwritten: {top}"
        );
        assert!(
            top.contains('┐'),
            "width {width}: right corner overwritten: {top}"
        );
        if top.contains("gpt") || top.contains("42s") {
            let after = top.split("UI Preview").nth(1).unwrap_or_default();
            assert!(
                after.starts_with('─'),
                "width {width}: no border cell after title: {top}"
            );
        }
        let center = if top.contains("Codex / gpt-test / Medium") {
            4
        } else if top.contains("gpt-test / Medium") {
            3
        } else if top.contains("gpt-test") {
            2
        } else if top.contains("gpt") && top.contains('…') {
            1
        } else {
            0
        };
        let right = if top.contains("$0.01") {
            let cost_at = top.find("$0.01").expect("cost");
            let time_at = top.find("42s").expect("cost without time");
            assert!(
                cost_at < time_at,
                "width {width}: cost must precede time: {top}"
            );
            2
        } else if top.contains("42s") {
            1
        } else {
            0
        };
        assert!(
            center <= prev_center,
            "width {width}: center rank increased {prev_center} -> {center}: {top}"
        );
        assert!(
            right <= prev_right,
            "width {width}: right rank increased {prev_right} -> {right}: {top}"
        );
        if width == 170 {
            assert_eq!(center, 4, "{top}");
            assert_eq!(right, 2, "{top}");
        }
        prev_center = center;
        prev_right = right;
    }
    drop(_guard);

    app.icon_mode = IconMode::Ascii;
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 44, 30);
    let (_y, top) = ui_preview_panel_top_row(&buffer);
    assert!(top.contains("UI Preview"), "{top}");
    assert!(!top.contains('…'), "ASCII border must not use …: {top}");
    drop(_guard);
}

#[test]
fn ui_preview_model_and_right_candidates_build_step_down_labels() {
    use super::super::ui_preview::{ui_preview_model_candidates, ui_preview_right_candidates};

    let codex = ui_preview_model_candidates(
        HarnessKind::Codex,
        Some("gpt-test"),
        Some("medium"),
        IconMode::Unicode,
    );
    assert_eq!(
        codex.iter().map(String::as_str).collect::<Vec<_>>(),
        vec!["Codex / gpt-test / Medium", "gpt-test / Medium", "gpt-test"]
    );
    assert_eq!(
        ui_preview_model_candidates(HarnessKind::Codex, None, None, IconMode::Unicode)
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec![
            "Codex / Automatic / Automatic",
            "Automatic / Automatic",
            "Automatic"
        ]
    );
    // Antigravity effort embedded in the model name is split out and titled.
    assert_eq!(
        ui_preview_model_candidates(
            HarnessKind::Antigravity,
            Some("gemini-helium-high"),
            None,
            IconMode::Unicode,
        )
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>(),
        vec!["Antigravity / Helium / High", "Helium / High", "Helium"]
    );

    let owned = |values: &[&str]| {
        values
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ui_preview_right_candidates(Some(42_000), Some(0.01), IconMode::Unicode),
        owned(&["$0.01 · 42s", "42s"])
    );
    assert_eq!(
        ui_preview_right_candidates(Some(42_000), Some(0.01), IconMode::Ascii),
        owned(&["$0.01 | 42s", "42s"])
    );
    assert_eq!(
        ui_preview_right_candidates(Some(83_000), None, IconMode::Unicode),
        owned(&["1m23s"])
    );
    assert_eq!(
        ui_preview_right_candidates(Some(3_599_000), None, IconMode::Unicode),
        owned(&["59m59s"])
    );
    assert_eq!(
        ui_preview_right_candidates(Some(3_600_000), None, IconMode::Unicode),
        owned(&["1h00m"])
    );
    assert_eq!(
        ui_preview_right_candidates(Some(3_605_000), None, IconMode::Unicode),
        owned(&["1h00m"])
    );
    assert_eq!(
        ui_preview_right_candidates(Some(3_905_000), None, IconMode::Unicode),
        owned(&["1h05m"])
    );
    assert!(ui_preview_right_candidates(None, Some(0.01), IconMode::Unicode).is_empty());

    // The shared fitter truncates the shortest candidate, then hides it.
    assert_eq!(
        fit_centered_model_header(&codex, 7, IconMode::Unicode).as_deref(),
        Some("gpt-te…")
    );
    assert_eq!(
        fit_centered_model_header(&codex, 6, IconMode::Ascii).as_deref(),
        Some("gpt...")
    );
    assert_eq!(
        fit_centered_model_header(&codex, 5, IconMode::Unicode),
        None
    );
}

#[test]
fn ui_preview_timeout_is_one_hour() {
    assert_eq!(crate::ui_preview_store::UI_PREVIEW_TIMEOUT_SECS, 3600);
    assert_eq!(
        super::super::ui_preview::PREVIEW_TIMEOUT,
        Duration::from_secs(3600)
    );
    assert_eq!(
        super::super::ui_preview::format_timeout_label(3600),
        "1 hour"
    );
    assert_eq!(
        super::super::ui_preview::format_timeout_label(7200),
        "2 hours"
    );
    assert_eq!(
        super::super::ui_preview::format_timeout_label(600),
        "10 minutes"
    );
    assert_eq!(
        super::super::ui_preview::format_timeout_label(60),
        "1 minute"
    );
    assert_eq!(
        super::super::ui_preview::format_timeout_label(1),
        "1 second"
    );
    assert_eq!(
        super::super::ui_preview::format_timeout_label(30),
        "30 seconds"
    );
}

#[test]
fn ui_preview_timed_out_message_uses_one_hour_and_renders_without_io() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let preview_id = Uuid::new_v4();
    let tab = UiPreviewTab::new(
        preview_id,
        UiPreviewSourceSpec::CurrentChanges {
            repo_root: root,
            custom_instructions: None,
        },
        None,
        test_run_profile(),
    );
    let tab_id = app.push_tab(MainTabKind::UiPreview(Box::new(tab)));
    app.activate_tab_by_id(tab_id);

    let _guard = super::super::guarded_fs::forbid_io();
    // Cold and warm loading frames render disk-free.
    let loading_cold = render_to_text(&mut app, 120, 40);
    assert!(
        loading_cold.contains("Preparing isolated worktrees"),
        "{loading_cold}"
    );
    let loading_warm = render_to_text(&mut app, 120, 40);
    assert!(
        loading_warm.contains("Preparing isolated worktrees"),
        "{loading_warm}"
    );

    app.ui_preview_finished(
        preview_id,
        super::super::ui_preview::UiPreviewRunOutcome::TimedOut,
    );
    let status = match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
        MainTabKind::UiPreview(tab) => tab.status.clone(),
        _ => panic!("expected UI preview tab"),
    };
    let UiPreviewTabStatus::Failed {
        message,
        profile,
        elapsed_ms,
    } = status
    else {
        panic!("expected Failed status after timeout");
    };
    assert_eq!(profile, Some(test_run_profile()));
    assert!(elapsed_ms.is_some());
    assert!(
        message.contains("UI preview timed out after 1 hour."),
        "{message}"
    );
    assert!(!message.contains("10 minutes"), "{message}");

    // Cold and warm timed-out frames render disk-free with the 1-hour
    // message, preserved top-border run info, and the Re-run action visible.
    let failed_cold = render_to_buffer(&mut app, 120, 40);
    let (_, failed_top) = ui_preview_panel_top_row(&failed_cold);
    assert!(
        failed_top.contains("Codex / gpt-test / Medium"),
        "{failed_top}"
    );
    let failed_cold_text = buffer_to_text(&failed_cold);
    assert!(
        failed_cold_text.contains("UI preview timed out after 1 hour."),
        "{failed_cold_text}"
    );
    assert!(
        failed_cold_text.contains("[ Re-run ]"),
        "{failed_cold_text}"
    );
    let (bottom_y, _) = ui_preview_panel_bottom_row(&failed_cold);
    let bar = buffer_row_text(&failed_cold, bottom_y - 1, 0, failed_cold.area.width);
    assert!(bar.contains("[ Re-run ]"), "{bar}");
    assert!(bar.contains("[r] Re-run  [Esc] Close"), "{bar}");
    assert!(
        failed_cold_text.contains("Use [ Re-run ] below (or press r) to try again."),
        "{failed_cold_text}"
    );
    assert!(
        !failed_cold_text.contains("Use [ Re-run ] above (or press r) to try again."),
        "{failed_cold_text}"
    );
    let failed_warm = render_to_text(&mut app, 120, 40);
    assert!(
        failed_warm.contains("UI preview timed out after 1 hour."),
        "{failed_warm}"
    );
    assert!(failed_warm.contains("[ Re-run ]"), "{failed_warm}");
    assert!(!failed_warm.contains("10 minutes"), "{failed_warm}");

    // A 1-hour timed-out snapshot renders 1h00m cleanly on the top border.
    let tab_index = app.tab_index_by_id(tab_id).unwrap();
    if let MainTabKind::UiPreview(tab) = &mut app.tabs[tab_index].kind
        && let UiPreviewTabStatus::Failed { elapsed_ms, .. } = &mut tab.status
    {
        *elapsed_ms = Some(3_600_000);
    }
    let one_hour = render_to_buffer(&mut app, 120, 40);
    let (_, one_hour_top) = ui_preview_panel_top_row(&one_hour);
    assert!(one_hour_top.contains("1h00m"), "{one_hour_top}");
    drop(_guard);
}

#[test]
fn ui_preview_detail_spacing_summary_removal_hidden_narrow_and_zero_changes() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/ui.rs"), "line\n").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let record = preview_record(&root);
    let tab_id = install_ready_preview(&mut app, record);
    let (tx, _rx) = mpsc::unbounded_channel();

    // Wide layout, cold and warm: blank row above the title and between the
    // title and description, sidebar flush with the panel top, and no
    // overall record summary in the per-change detail pane.
    let _guard = super::super::guarded_fs::forbid_io();
    for _pass in 0..2 {
        let buffer = render_to_buffer(&mut app, 140, 40);
        let (top_y, _) = ui_preview_panel_top_row(&buffer);
        let detail_x = text_position_in_row(&buffer, "┐", top_y + 1)
            .expect("sidebar corner")
            .0
            + 1;
        let panel_right = text_position_in_row(&buffer, "┐", top_y)
            .expect("panel right")
            .0;
        let detail_row = |y: u16| buffer_row_text(&buffer, y, detail_x, panel_right - detail_x);
        let above = buffer_row_text(&buffer, top_y + 1, 0, buffer.area.width);
        assert!(above.contains("UI Changes (1)"), "{above}");
        assert!(
            detail_row(top_y + 1).trim().is_empty(),
            "top_y+1 detail: {:?}",
            detail_row(top_y + 1)
        );
        let title_row = buffer_row_text(&buffer, top_y + 2, 0, buffer.area.width);
        assert!(title_row.contains("1. New header button"), "{title_row}");
        assert!(
            detail_row(top_y + 2)
                .trim_start()
                .starts_with("New header button"),
            "top_y+2 detail: {:?}",
            detail_row(top_y + 2)
        );
        assert!(
            detail_row(top_y + 3).trim().is_empty(),
            "top_y+3 detail: {:?}",
            detail_row(top_y + 3)
        );
        assert!(
            detail_row(top_y + 4)
                .trim_start()
                .starts_with("Adds a Preview button to the header."),
            "top_y+4 detail: {:?}",
            detail_row(top_y + 4)
        );
        assert!(
            !buffer_to_text(&buffer).contains("Header gains a button."),
            "record summary leaked into per-change detail"
        );
    }
    drop(_guard);

    // Hidden sidebar (`l`): the same blank lines frame the title.
    app.handle_ui_preview_tab_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE), &tx);
    let _guard = super::super::guarded_fs::forbid_io();
    for _pass in 0..2 {
        let buffer = render_to_buffer(&mut app, 140, 40);
        let (top_y, top) = ui_preview_panel_top_row(&buffer);
        let left = text_position_in_row(&buffer, "┌", top_y)
            .expect("panel left")
            .0;
        let right = text_position_in_row(&buffer, "┐", top_y)
            .expect("panel right")
            .0;
        let inner_x = left + 1;
        let inner_w = right - left - 1;
        let inner_row = |y: u16| buffer_row_text(&buffer, y, inner_x, inner_w);
        assert!(!top.contains("UI Changes"), "{top}");
        assert!(
            inner_row(top_y + 1).trim().is_empty(),
            "{:?}",
            inner_row(top_y + 1)
        );
        assert!(
            inner_row(top_y + 2)
                .trim_start()
                .starts_with("New header button"),
            "{:?}",
            inner_row(top_y + 2)
        );
        assert!(
            inner_row(top_y + 3).trim().is_empty(),
            "{:?}",
            inner_row(top_y + 3)
        );
        assert!(
            inner_row(top_y + 4)
                .trim_start()
                .starts_with("Adds a Preview button to the header."),
            "{:?}",
            inner_row(top_y + 4)
        );
        assert!(!buffer_to_text(&buffer).contains("Header gains a button."));
    }
    drop(_guard);

    // Narrow stacked layout (sidebar restored): list strip on top, then the
    // same blank/title/blank framing inside the detail pane below it.
    app.handle_ui_preview_tab_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE), &tx);
    assert_eq!(app.active_tab_id(), Some(tab_id));
    let _guard = super::super::guarded_fs::forbid_io();
    for _pass in 0..2 {
        let buffer = render_to_buffer(&mut app, 50, 24);
        let (top_y, _) = ui_preview_panel_top_row(&buffer);
        let left = text_position_in_row(&buffer, "┌", top_y)
            .expect("panel left")
            .0;
        let right = text_position_in_row(&buffer, "┐", top_y)
            .expect("panel right")
            .0;
        let inner_x = left + 1;
        let inner_w = right - left - 1;
        let inner_row = |y: u16| buffer_row_text(&buffer, y, inner_x, inner_w);
        assert!(
            inner_row(top_y + 4).trim().is_empty(),
            "{:?}",
            inner_row(top_y + 4)
        );
        assert!(
            inner_row(top_y + 5)
                .trim_start()
                .starts_with("New header button"),
            "{:?}",
            inner_row(top_y + 5)
        );
        assert!(
            inner_row(top_y + 6).trim().is_empty(),
            "{:?}",
            inner_row(top_y + 6)
        );
        assert!(
            inner_row(top_y + 7)
                .trim_start()
                .starts_with("Adds a Preview button to the header."),
            "{:?}",
            inner_row(top_y + 7)
        );
        assert!(!buffer_to_text(&buffer).contains("Header gains a button."));
    }
    drop(_guard);

    // Zero changes: the overall summary is still shown, the zoom button is
    // hidden, and the bottom bar keeps Re-run with its Close hint.
    let mut empty_app = TuiApp::new(root.clone()).unwrap();
    empty_app.skip_onboarding();
    let mut empty_record = preview_record(&root);
    empty_record.changes.clear();
    let empty_tab_id = install_ready_preview(&mut empty_app, empty_record);
    let _guard = super::super::guarded_fs::forbid_io();
    for _pass in 0..2 {
        let buffer = render_to_buffer(&mut empty_app, 140, 40);
        let text = buffer_to_text(&buffer);
        assert!(text.contains("Header gains a button."), "{text}");
        assert!(text.contains("1 changed file(s) reviewed"), "{text}");
        let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
        let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
        assert!(bar.contains("[ Re-run ]"), "{bar}");
        assert!(bar.contains("[r] Re-run  [Esc] Close"), "{bar}");
        assert!(!bar.contains("[z:"), "{bar}");
        assert!(!text.contains("[z:"), "{text}");
    }
    match &empty_app.tabs[empty_app.tab_index_by_id(empty_tab_id).unwrap()].kind {
        MainTabKind::UiPreview(tab) => {
            assert!(tab.zoom_rect.is_none(), "zoom hit rect must stay None");
            assert!(tab.rerun_rect.is_some(), "rerun hit rect must be set");
        }
        _ => panic!("expected UI preview tab"),
    }
    drop(_guard);
}

#[test]
fn ui_preview_wheel_over_top_blank_row_scrolls_detail_without_changing_selection() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/ui.rs"), "line\n").unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let mut record = preview_record(&root);
    record.changes[0].description = "Alpha bravo charlie delta echo foxtrot golf hotel \
         india juliet kilo lima mike november oscar papa quebec romeo sierra tango uniform. "
        .repeat(8);
    let mut second = record.changes[0].clone();
    second.title = "Second header change".into();
    record.changes.push(second);
    let tab_id = install_ready_preview(&mut app, record);

    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let (top_y, _) = ui_preview_panel_top_row(&buffer);
    let meta_area = match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
        MainTabKind::UiPreview(tab) => tab.meta_area.expect("meta area"),
        _ => panic!("expected UI preview tab"),
    };
    assert_eq!(meta_area.y, top_y + 1, "meta area starts at the blank row");
    let detail_x = text_position_in_row(&buffer, "┐", top_y + 1)
        .expect("sidebar corner")
        .0
        + 1;
    let panel_right = text_position_in_row(&buffer, "┐", top_y)
        .expect("panel right")
        .0;
    let detail_at = |y: u16| buffer_row_text(&buffer, y, detail_x, panel_right - detail_x);
    assert!(
        detail_at(top_y + 1).trim().is_empty(),
        "{:?}",
        detail_at(top_y + 1)
    );
    assert!(
        detail_at(top_y + 2)
            .trim_start()
            .starts_with("New header button"),
        "{:?}",
        detail_at(top_y + 2)
    );
    drop(_guard);

    // Wheel over the blank row (inside meta_area) scrolls the detail pane
    // only; the sidebar selection stays on the first change.
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: meta_area.x + 1,
        row: meta_area.y,
        modifiers: KeyModifiers::NONE,
    });
    match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
        MainTabKind::UiPreview(tab) => {
            assert_eq!(tab.detail_scroll, 1, "wheel must scroll detail by one row");
            assert_eq!(tab.selected_change, 0, "wheel must not change selection");
        }
        _ => panic!("expected UI preview tab"),
    }

    // Warm render: row 0 (the blank line) has scrolled off cleanly and the
    // title is now the first visible detail row.
    let _guard = super::super::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let _again = render_to_buffer(&mut app, 140, 40);
    let (top_y, _) = ui_preview_panel_top_row(&buffer);
    let above = buffer_row_text(&buffer, top_y + 1, 0, buffer.area.width);
    assert!(above.contains("UI Changes (2)"), "{above}");
    let detail_x = text_position_in_row(&buffer, "┐", top_y + 1)
        .expect("sidebar corner")
        .0
        + 1;
    let panel_right = text_position_in_row(&buffer, "┐", top_y)
        .expect("panel right")
        .0;
    let first_detail = buffer_row_text(&buffer, top_y + 1, detail_x, panel_right - detail_x);
    assert!(
        first_detail.trim_start().starts_with("New header button"),
        "blank row must scroll off: {first_detail:?}"
    );
    match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
        MainTabKind::UiPreview(tab) => assert_eq!(tab.selected_change, 0),
        _ => panic!("expected UI preview tab"),
    }
    drop(_guard);
}

#[test]
fn ui_preview_bottom_bar_mouse_clicks_and_tight_height() {
    let (_temp, root) = temp_root();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/ui.rs"), "line\n").unwrap();

    // Zoom and Back-to-Dialog clicks at their rendered bottom-bar coords.
    {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _enter = runtime.enter();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.skip_onboarding();
        let tab_id = install_ready_preview(&mut app, preview_record(&root));
        let dialog = CompletionResultDialog {
            fix_approval: None,
            fix_origin: None,
            history: None,
            task_id: Uuid::new_v4(),
            step_id: "implement".into(),
            title: "Implement".into(),
            difficulty: None,
            execution: Some(1),
            origin: None,
            preview_available: true,
            ui_preview_summary: None,
            result: CompletionResult::Implementation(
                ImplementationResult {
                    summary: "s".into(),
                    validation_summary: "v".into(),
                    changed_files: vec!["src/ui.rs".into()],
                    file_line_stats: None,
                    patch_artifact: None,
                },
                ImplementationPresentation::Cumulative,
            ),
            plan_reading: PlanReading::default(),
            body_scroll: 0,
        };
        let tab_index = app.tab_index_by_id(tab_id).unwrap();
        if let MainTabKind::UiPreview(tab) = &mut app.tabs[tab_index].kind {
            tab.destination = Some(Box::new(ImplementReturn {
                opened: Instant::now(),
                pane: u64::MAX,
                tab: u64::MAX,
                owner: None,
                owner_task: None,
                reading: None,
                dialog: ImplementDialog::Preview(Box::new(dialog)),
            }));
        }
        let (tx, _rx) = mpsc::unbounded_channel();
        let (log_tx, _log_rx) = mpsc::unbounded_channel();

        let _guard = super::super::guarded_fs::forbid_io();
        // Very short panes render disk-free and keep the bar on the last row.
        for height in [12u16, 10, 8] {
            let buffer = render_to_buffer(&mut app, 140, height);
            let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
            let bar = buffer_row_text(&buffer, bottom_y - 1, 0, buffer.area.width);
            assert!(bar.contains("[ Re-run ]"), "height {height}: {bar}");
        }
        let buffer = render_to_buffer(&mut app, 140, 40);
        let _warm = render_to_buffer(&mut app, 140, 40);
        let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
        let bar_y = bottom_y - 1;
        let (zoom_x, _) = text_position_in_row(&buffer, "[z: Side-by-side]", bar_y)
            .expect("zoom button on bottom bar");
        drop(_guard);

        app.handle_mouse_event_with_channels(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: zoom_x + 1,
                row: bar_y,
                modifiers: KeyModifiers::NONE,
            },
            &tx,
            &log_tx,
        )
        .unwrap();
        match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
            MainTabKind::UiPreview(tab) => {
                assert_eq!(
                    tab.zoom,
                    UiPreviewZoom::BeforeOnly,
                    "zoom click must cycle zoom"
                )
            }
            _ => panic!("expected UI preview tab"),
        }

        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 40);
        let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
        let bar_y = bottom_y - 1;
        let bar = buffer_row_text(&buffer, bar_y, 0, buffer.area.width);
        assert!(bar.contains("[z: Before only]"), "{bar}");
        assert!(bar.contains("[ Back to Dialog ]"), "{bar}");
        let (back_x, _) =
            text_position_in_row(&buffer, "[ Back to Dialog ]", bar_y).expect("back button");
        drop(_guard);

        app.handle_mouse_event_with_channels(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: back_x + 1,
                row: bar_y,
                modifiers: KeyModifiers::NONE,
            },
            &tx,
            &log_tx,
        )
        .unwrap();
        assert!(
            app.tab_by_id(tab_id).is_none(),
            "Back to Dialog click must close the preview tab"
        );
    }

    // Cancel click on a Loading preview sets the cancelled status message.
    {
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.skip_onboarding();
        let tab = UiPreviewTab::new(
            Uuid::new_v4(),
            UiPreviewSourceSpec::CurrentChanges {
                repo_root: root.clone(),
                custom_instructions: None,
            },
            None,
            test_run_profile(),
        );
        let tab_id = app.push_tab(MainTabKind::UiPreview(Box::new(tab)));
        let (tx, _rx) = mpsc::unbounded_channel();
        let (log_tx, _log_rx) = mpsc::unbounded_channel();
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 40);
        let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
        let bar_y = bottom_y - 1;
        let (cancel_x, _) =
            text_position_in_row(&buffer, "[ Cancel ]", bar_y).expect("cancel button");
        drop(_guard);
        app.handle_mouse_event_with_channels(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: cancel_x + 1,
                row: bar_y,
                modifiers: KeyModifiers::NONE,
            },
            &tx,
            &log_tx,
        )
        .unwrap();
        assert_eq!(
            app.status_message.as_deref(),
            Some("UI preview cancelled"),
            "cancel click must report cancellation"
        );
        match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
            MainTabKind::UiPreview(tab) => {
                assert!(matches!(tab.status, UiPreviewTabStatus::Loading { .. }));
            }
            _ => panic!("expected UI preview tab"),
        }
    }

    // Re-run click on a Ready preview restarts it as Loading with a new id.
    {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut app = TuiApp::new(root.clone()).unwrap();
        app.skip_onboarding();
        let tab_id = install_ready_preview(&mut app, preview_record(&root));
        let old_preview_id = match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
            MainTabKind::UiPreview(tab) => tab.preview_id,
            _ => panic!("expected UI preview tab"),
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let (log_tx, _log_rx) = mpsc::unbounded_channel();
        let _guard = super::super::guarded_fs::forbid_io();
        let buffer = render_to_buffer(&mut app, 140, 40);
        let (bottom_y, _) = ui_preview_panel_bottom_row(&buffer);
        let bar_y = bottom_y - 1;
        let (rerun_x, _) =
            text_position_in_row(&buffer, "[ Re-run ]", bar_y).expect("rerun button");
        drop(_guard);
        let _enter = runtime.enter();
        app.handle_mouse_event_with_channels(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rerun_x + 1,
                row: bar_y,
                modifiers: KeyModifiers::NONE,
            },
            &tx,
            &log_tx,
        )
        .unwrap();
        match &app.tabs[app.tab_index_by_id(tab_id).unwrap()].kind {
            MainTabKind::UiPreview(tab) => {
                assert!(
                    matches!(tab.status, UiPreviewTabStatus::Loading { .. }),
                    "rerun click must restart the preview"
                );
                assert_ne!(
                    tab.preview_id, old_preview_id,
                    "rerun must mint a new preview id"
                );
            }
            _ => panic!("expected UI preview tab"),
        }
    }
}

#[test]
fn ui_preview_runner_timeout_preserves_parent_token_and_custom_instructions_do_not_collide() {
    let (_temp, root) = temp_git_root();
    write_forgra_config(
        &root,
        &json!({
            "harness_profiles": {
                "preview": {"harness": "antigravity", "model": "test-model", "effort": "high"}
            },
            "roles": {"ui_preview": "preview"}
        })
        .to_string(),
    );
    fs::write(root.join("ui.txt"), "after change\n").unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(
        HarnessKind::Antigravity,
        Arc::new(FakeUiPreviewAdapter {
            calls: calls.clone(),
            write_images: true,
            stream_forever: false,
            expected_timeout: Duration::from_secs(30),
        }),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();

    // 1. Non-custom preview runs once; custom-instructions preview on the SAME diff
    // must NOT falsely hit the non-custom cache!
    let plain = UiPreviewSourceSpec::CurrentChanges {
        repo_root: root.clone(),
        custom_instructions: None,
    };
    let custom = UiPreviewSourceSpec::CurrentChanges {
        repo_root: root.clone(),
        custom_instructions: Some("focus only on footer".into()),
    };
    let first = runtime.block_on(super::super::ui_preview::run_ui_preview_with_adapters(
        adapters.clone(),
        Duration::from_secs(30),
        root.clone(),
        Uuid::new_v4(),
        plain,
        false,
        BTreeSet::new(),
        CancellationToken::new(),
        tx.clone(),
    ));
    assert!(matches!(
        first,
        super::super::ui_preview::UiPreviewRunOutcome::Completed(_)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let second = runtime.block_on(super::super::ui_preview::run_ui_preview_with_adapters(
        adapters.clone(),
        Duration::from_secs(30),
        root.clone(),
        Uuid::new_v4(),
        custom.clone(),
        false,
        BTreeSet::new(),
        CancellationToken::new(),
        tx,
    ));
    assert!(matches!(
        second,
        super::super::ui_preview::UiPreviewRunOutcome::Completed(_)
    ));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "custom instructions must not reuse non-custom cache"
    );

    // 2. Timing out a headless run must NOT cancel the caller's parent CancellationToken.
    let mut slow_adapters = HarnessAdapterMap::new();
    slow_adapters.insert(
        HarnessKind::Antigravity,
        Arc::new(FakeUiPreviewAdapter {
            calls: calls.clone(),
            write_images: false,
            stream_forever: true,
            expected_timeout: Duration::from_millis(80),
        }),
    );
    let parent_token = CancellationToken::new();
    let result = runtime.block_on(crate::ui_preview_runner::run_ui_preview_headless(
        slow_adapters,
        crate::ui_preview_runner::UiPreviewRunConfig {
            base: root.clone(),
            config_base: None,
            preview_id: Uuid::new_v4(),
            source: custom,
            patch_input: None,
            timeout: Duration::from_millis(80),
            keep_ids: BTreeSet::new(),
            token: parent_token.clone(),
            force_rerun: true,
            progress_callback: None,
        },
    ));
    assert!(matches!(
        result,
        crate::ui_preview_runner::UiPreviewExecutionResult::TimedOut
    ));
    assert!(
        !parent_token.is_cancelled(),
        "UI preview timeout must cancel only its child token, not the caller's task token"
    );
}

#[test]
fn git_step_completion_and_approval_dialogs_show_preview_recover_snapshot_and_stay_disk_free() {
    let (_temp, root) = temp_git_root();
    let mut record = preview_record(&root);
    let preview_id = record.id;
    let cache_images = crate::ui_preview_store::preview_images_dir(&root, preview_id);
    let snapshot_dir = root.join(".forgra").join("test-git-snapshot");
    crate::ui_preview_store::save_preview(&root, &record).unwrap();
    crate::ui_preview_store::save_task_ui_preview_snapshot(&snapshot_dir, &record, &cache_images)
        .unwrap();
    // Evict `.forgra/ui-previews/<id>/` to prove clicking `[ Preview UI ]` recovers from snapshot.
    fs::remove_dir_all(crate::artifacts::ui_previews_root(&root)).unwrap();

    // 1. Completed Git step preview dialog: shows status line, `[ Preview UI ]`,
    // renders disk-free (cold and warm), opens saved preview from snapshot, and restores on close.
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let mut recent = dashboard_recent_task(&root, "workflow", TaskStatus::Completed);
    recent.metadata.updated_at = OffsetDateTime::now_utc();
    let exec_seq =
        recent
            .metadata
            .record_step_execution_start("git", 1, OffsetDateTime::UNIX_EPOCH);
    let task_id = recent.metadata.id;
    crate::artifacts::ArtifactStore::create(&root, &recent.metadata).unwrap();
    app.recent_tasks = vec![recent];
    app.refresh_tasks();
    record.source = UiPreviewSourceSpec::TaskStep {
        task_id,
        step_id: "git".into(),
        execution_sequence: Some(exec_seq),
        title_hint: "git".into(),
    };
    let summary = GitStepUiPreviewSummary {
        preview_id,
        snapshot_dir: Some(snapshot_dir.clone()),
        change_count: 1,
        warning: None,
    };
    let dialog = CompletionResultDialog {
        fix_approval: None,
        fix_origin: None,
        history: None,
        task_id,
        step_id: "git".into(),
        title: "Git commit message".into(),
        difficulty: None,
        execution: Some(exec_seq),
        origin: Some(TaskCardDialogOwner {
            scope: TaskDetailHitScope::Dashboard,
            selection: TaskCardSelection::Recent(task_id),
        }),
        preview_available: true,
        ui_preview_summary: Some(summary.clone()),
        result: CompletionResult::Git(crate::workflows::types::CommitMessage {
            subject: "Add banner UI".into(),
            body: Some("Includes header adjustment.".into()),
        }),
        plan_reading: PlanReading::default(),
        body_scroll: 0,
    };
    assert!(dialog.supports_preview_ui());
    app.show_step_preview(dialog);
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(app_tx.clone());

    let (col, row) = {
        let _guard = super::super::guarded_fs::forbid_io();
        let cold = render_to_text(&mut app, 120, 40);
        assert!(cold.contains("Add banner UI"), "{cold}");
        assert!(
            cold.contains("UI Preview: 1 visual change(s) captured"),
            "{cold}"
        );
        assert!(cold.contains("[ Preview UI ]"), "{cold}");
        let buf = render_to_buffer(&mut app, 120, 40);
        text_position(&buf, "[ Preview UI ]").expect("[ Preview UI ] button on git dialog")
    };
    app.handle_mouse_event_with_channels(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col + 1,
            row,
            modifiers: KeyModifiers::NONE,
        },
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(app.pending_completion_result_dialog().is_none());
    let tab_id = app.active_tab_id().unwrap();
    assert!(matches!(
        app.tab_by_id(tab_id).map(|t| &t.kind),
        Some(MainTabKind::UiPreview(_))
    ));
    // Wait for background snapshot-recovery loader to publish UiPreviewLoaded.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut loaded = false;
    while Instant::now() < deadline {
        if let Ok(message) = app_rx.try_recv() {
            if matches!(message, TuiMessage::UiPreviewLoaded { .. }) {
                app.handle_tui_message(message);
                loaded = true;
                break;
            }
        } else {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(
        loaded,
        "expected UiPreviewLoaded from task snapshot recovery"
    );
    match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::UiPreview(tab) => {
            assert_eq!(tab.record().expect("recovered record").id, preview_id);
        }
        _ => panic!("expected Ready UI preview tab"),
    }
    // Closing the tab returns to the originating Git step preview dialog.
    app.close_tab_by_id(tab_id);
    assert!(
        app.pending_completion_result_dialog().is_some(),
        "closing UI preview tab must restore git step completion dialog"
    );
    drop(app);

    // 2. Manual Git approval dialog (built from real task metadata) shows status line
    // + `[ Preview UI ]`, stays disk-free, and opens/returns cleanly.
    let mut run = waiting_question_task_with_id(
        &root,
        None,
        "checkpoint",
        "git",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "git".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        step_artifact_path(&run, "git"),
        &json!({
            "subject": "Manual git approval subject",
            "body": null
        }),
    )
    .unwrap();
    let question_path = pending_question_path(&run, "git");
    let mut question_json: serde_json::Value = read_json(&question_path).unwrap();
    question_json["output_schema"] = json!({
        "title": "CommitMessage",
        "type": "object"
    });
    write_json(&question_path, &question_json).unwrap();
    let seq = run
        .metadata
        .record_step_execution_start("git", 1, OffsetDateTime::UNIX_EPOCH);
    run.metadata
        .step_executions
        .iter_mut()
        .find(|e| e.sequence == seq)
        .unwrap()
        .ui_preview = Some(crate::artifacts::TaskUiPreviewRef {
        preview_id,
        snapshot_dir: String::new(),
        diff_digest: "d".into(),
        change_count: 0,
        summary: String::new(),
        cache_hit: false,
        warning: Some("UI preview timed out".into()),
    });
    crate::artifacts::ArtifactStore::open(&root, run.metadata.id)
        .unwrap()
        .replace_metadata(&run.metadata)
        .unwrap();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    app.recent_tasks = vec![run];
    app.refresh_tasks();
    assert!(app.pending_user_question_dialog().is_some());
    {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(&mut app, 120, 40);
            assert!(text.contains("Manual git approval subject"), "{text}");
            assert!(
                text.contains("UI Preview warning: UI preview timed out"),
                "{text}"
            );
            assert!(text.contains("[ Preview UI ]"), "{text}");
        }
    }
}

#[test]
fn ui_preview_tab_non_destructive_clamping_preserves_detail_scroll_and_responds_on_first_tick() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root.clone()).unwrap();
    app.skip_onboarding();
    let mut record = preview_record(&root);
    record.changes[0].description = (1..=30)
        .map(|i| format!("Detail description line {i:02} describing visual changes"))
        .collect::<Vec<_>>()
        .join("\n");
    let tab_id = install_ready_preview(&mut app, record);
    if let Some(MainTab {
        kind: MainTabKind::UiPreview(tab),
        ..
    }) = app.tab_mut_by_id(tab_id)
    {
        tab.focus = UiPreviewFocus::Images;
    }

    // Render at shorter height (18 -> meta_h = 4) and scroll near bottom of metadata.
    let _ = render_to_buffer(&mut app, 100, 18);
    let (app_tx, _rx) = mpsc::unbounded_channel();
    for _ in 0..5 {
        app.handle_ui_preview_tab_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &app_tx,
        );
    }
    let short_before = render_to_buffer(&mut app, 100, 18);
    let saved_scroll = match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::UiPreview(tab) => tab.detail_scroll,
        _ => unreachable!(),
    };
    assert!(saved_scroll > 10);

    // Temporarily render taller (height 48 -> meta_h = 12): stored detail_scroll stays intact.
    let _ = render_to_buffer(&mut app, 100, 48);
    let (after_tall_scroll, tall_max) = match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::UiPreview(tab) => (tab.detail_scroll, tab.detail_max_scroll.unwrap()),
        _ => unreachable!(),
    };
    assert!(saved_scroll > tall_max);
    assert_eq!(
        after_tall_scroll, saved_scroll,
        "temporary height growth must not overwrite UiPreviewTab.detail_scroll"
    );

    // Returning to height 18 restores exact rendered view.
    let short_after = render_to_buffer(&mut app, 100, 18);
    assert_eq!(buffer_to_text(&short_after), buffer_to_text(&short_before));

    // While clamped at height 48, first Up key moves immediately from the clamped top.
    let _ = render_to_buffer(&mut app, 100, 48);
    app.handle_ui_preview_tab_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &app_tx);
    let after_up = match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::UiPreview(tab) => tab.detail_scroll,
        _ => unreachable!(),
    };
    assert_eq!(
        after_up,
        tall_max.saturating_sub(1),
        "first scroll-up tick from clamped UiPreviewTab must move immediately"
    );
}
