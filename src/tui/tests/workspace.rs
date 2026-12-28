use super::*;

#[test]
fn git_diff_restores_the_hunk_at_the_saved_cursor_and_keeps_viewport_context() {
    let document = synthetic_diff_document(
        &["old-1", "a", "b", "c", "d", "old-2"],
        &["new-1", "a", "b", "c", "d", "new-2"],
    );
    let mut saved = synthetic_diff_tab(document.clone());
    saved.layout_mode = GitDiffLayoutMode::Unified;
    navigate_git_diff_hunk(&mut saved, 1, 120);

    let mut restored = synthetic_diff_tab(document);
    restore_git_diff_tab_position(
        &mut restored,
        saved.layout_mode,
        saved.collapse_unchanged,
        saved.cursor_anchor.clone(),
        saved.viewport_anchor.clone(),
    );
    assert_eq!(restored.cursor_anchor, saved.cursor_anchor);
    assert_eq!(restored.viewport_anchor, saved.viewport_anchor);
    assert_eq!((restored.cursor, restored.scroll), (6, 3));
    assert_eq!(restored.hunk_index, Some(1));
    navigate_git_diff_hunk(&mut restored, -1, 120);
    assert_eq!((restored.cursor, restored.scroll), (0, 0));
    assert_eq!(restored.hunk_index, Some(0));
}

#[tokio::test(flavor = "current_thread")]
async fn review_denies_workspace_approval() {
    let (_temp, root) = temp_root();
    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let mut options = codex_launch_options("prompt");
    options.harness_options.approval_policy = Some(ApprovalPolicy::Auto);
    options.preset = InteractivePreset::Review;
    for (method, params, expected) in [
        ("item/fileChange/requestApproval", json!({}), false),
        (
            "item/commandExecution/requestApproval",
            json!({"command":"git diff --check"}),
            true,
        ),
        (
            "item/commandExecution/requestApproval",
            json!({"command":"git remote -v"}),
            false,
        ),
        (
            "item/commandExecution/requestApproval",
            json!({"command":"git ls-files", "cmd":"git add ."}),
            false,
        ),
    ] {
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
                app_tx: app_tx.clone(),
            },
            method,
            params: &params,
        })
        .await
        .unwrap();

        assert_eq!(approved, expected);
    }
    assert!(app_rx.try_recv().is_err());
}

#[test]
fn new_tui_workspace_state_round_trips() {
    let (_temp, root) = temp_root();
    let state = TuiState {
        side_panel_visible: Some(true),
        active_side_panel: Some("explorer".to_owned()),
        focus_pane: Some("main".to_owned()),
        active_pane_id: Some(7),
        active_tab_id: Some(42),
        next_tab_id: Some(43),
        next_pane_id: Some(8),
        explorer_expanded_paths: vec![".".to_owned(), "src".to_owned()],
        explorer_selected_path: Some("src/lib.rs".to_owned()),
        git_panel_focus: Some("status".to_owned()),
        tabs: vec![WorkspaceTabState {
            id: 42,
            kind: WorkspaceTabKindState::Core {
                view: "dashboard".to_owned(),
            },
        }],
        pane_tree: Some(WorkspacePaneNode::Leaf {
            id: 7,
            tab_ids: vec![42],
            active: 0,
            tab_scroll: 0,
        }),
        ..TuiState::default()
    };

    save_tui_state(&root, state.clone()).unwrap();
    let (loaded, warning) = load_tui_state(&root);

    assert!(warning.is_none());
    assert_eq!(loaded, state);
}

#[test]
fn git_diff_workspace_state_round_trips_current_fields_and_rejects_legacy_fields() {
    let (_temp, root) = temp_root();
    let tab = WorkspaceTabState {
        id: 9,
        kind: WorkspaceTabKindState::GitDiff {
            target: WorkspaceGitDiffTargetState::Worktree {
                path: "src/lib.rs".to_owned(),
                old_path: None,
                status: "unstaged".to_owned(),
            },
            layout_mode: "unified".to_owned(),
            collapse_unchanged: false,
            cursor_anchor: Some(GitDiffAnchor {
                old_line: Some(12),
                new_line: Some(13),
                side: GitDiffAnchorSide::New,
            }),
            viewport_anchor: Some(GitDiffAnchor {
                old_line: Some(8),
                new_line: Some(8),
                side: GitDiffAnchorSide::Both,
            }),
        },
    };
    let state = TuiState {
        tabs: vec![tab.clone()],
        ..TuiState::default()
    };
    save_tui_state(&root, state).unwrap();
    let (loaded, warning) = load_tui_state(&root);
    assert!(warning.is_none());
    assert_eq!(loaded.tabs, vec![tab]);

    assert!(
        serde_json::from_value::<WorkspaceTabState>(serde_json::json!({
            "id": 10,
            "kind": "git_diff",
            "target": { "target": "worktree", "path": "src/lib.rs", "status": "unstaged" },
            "scroll": 3,
            "hunk_index": 1
        }))
        .is_err()
    );
}

#[test]
fn workspace_restore_expanded_task_tab_with_large_transcript_keeps_input_responsive() {
    let (_temp, root) = temp_root();
    let step_ids = ["plan", "implement", "tests", "review", "git"];
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = step_ids
        .iter()
        .map(|step_id| StepTaskMetadata {
            id: (*step_id).to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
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
        })
        .collect();
    record_test_step_executions(&mut metadata);
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    write_test_latest_execution_transcript(&store, &"restored transcript line\n".repeat(250_000));
    let expanded_output_steps = (1..=step_ids.len())
        .map(|sequence| format!("exec:{sequence}"))
        .collect::<BTreeSet<_>>();
    save_tui_state(
        &root,
        TuiState {
            active_tab_id: Some(40),
            tabs: vec![WorkspaceTabState {
                id: 40,
                kind: WorkspaceTabKindState::Task {
                    history: None,
                    task_id,
                    scroll: 0,
                    output_scroll: 0,
                    output_focus: Some("content".to_owned()),
                    selected_output: 0,
                    selected_output_key: Some(WorkspaceTaskOutputSelectionKey::LiveTranscript {
                        step_id: "git".to_owned(),
                    }),
                    expanded_output_steps,
                },
            }],
            pane_tree: Some(WorkspacePaneNode::Leaf {
                id: 1,
                tab_ids: vec![40],
                active: 0,
                tab_scroll: 0,
            }),
            ..TuiState::default()
        },
    )
    .unwrap();
    let (app_tx, log_tx) = test_channels();

    save_tui_onboarding_marker_config(&root, false, "2026-06-30T00:00:00Z").unwrap();
    let startup = Instant::now();
    let mut app = TuiApp::new(root).unwrap();
    let startup_elapsed = startup.elapsed();

    assert!(
        startup_elapsed < Duration::from_secs(2),
        "restored expanded task tab startup took {startup_elapsed:?}"
    );
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.task_id == task_id
    ));
    assert_eq!(app.focus_pane, FocusPane::Main);
    assert!(!app.shared_composer_expanded);
    app.handle_key(ctrl_key('i'), &app_tx, &log_tx).unwrap();

    let typing_events = "responsive"
        .chars()
        .map(|ch| Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)))
        .collect::<Vec<_>>();
    handle_terminal_event_batch_direct(&mut app, &app_tx, &log_tx, typing_events, Instant::now())
        .unwrap();

    assert_eq!(app.composer.prompt, "responsive");
}
