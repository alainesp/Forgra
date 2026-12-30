use super::*;
use crate::tui::composer::steering::Action as SteeringAction;

#[test]
fn task_display_name_prefers_commit_subject_from_artifacts() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new(
        "test",
        root.clone(),
        Some(WorkflowInput {
            user_prompt: "Implement dashboard cards with a longer user prompt".to_owned(),
            target: root.clone(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![
        StepTaskMetadata {
            id: "plan".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("01-plan/plan.md".to_owned()),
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
        },
        StepTaskMetadata {
            id: "git".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/git.json".to_owned()),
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
        },
    ];
    metadata.set_test_graph(task_title_test_graph(&root));
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "Dashboard card plan that should lose")
        .unwrap();
    store
        .write_artifact(
            "git",
            &serde_json::json!({
                "subject": "Render dashboard cards",
                "body": null
            }),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    let metadata = store.read_metadata().unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    assert_eq!(task_display_name(&run), "Render dashboard cards");
}

#[test]
fn task_output_hides_raw_logs_and_fileless_executions() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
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
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.stdout_path("plan").parent().unwrap()).unwrap();
    fs::write(store.stdout_path("plan"), vec![0xff; 8 * 1024]).unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    let entries = task_output_entries(&run, &BTreeSet::from(["exec:1".to_owned()]));

    assert_eq!(task_output_folder_labels(&entries), ["Execution history"]);
}

#[test]
fn task_output_entries_are_empty_without_step_executions() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/plan.md".to_owned()),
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
    store.write_markdown_artifact("plan", "# Plan\n").unwrap();
    store.write_logs("plan", "legacy stdout", "").unwrap();
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    assert!(task_output_entries(&run, &BTreeSet::new()).is_empty());
    assert!(task_output_entries(&run, &BTreeSet::from(["plan".to_owned()])).is_empty());
}

#[test]
fn task_output_browser_omits_uncontained_artifact_paths() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("01-implement/output.json".to_owned()),
        patch: Some("01-implement/patch.patch".to_owned()),
        auxiliary_artifacts: vec![
            StepAuxiliaryArtifact {
                label: "valid.json".to_owned(),
                path: "01-implement/valid.json".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
            StepAuxiliaryArtifact {
                label: "missing.json".to_owned(),
                path: "01-implement/missing.json".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
            StepAuxiliaryArtifact {
                label: "parent.json".to_owned(),
                path: "01-implement/../parent.json".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
            StepAuxiliaryArtifact {
                label: "root-only".to_owned(),
                path: "01-implement".to_owned(),
                kind: StepAuxiliaryArtifactKind::Output,
            },
        ],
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
    record_test_step_executions(&mut metadata);
    metadata.step_executions[0].artifact_paths = metadata.steps[0]
        .auxiliary_artifacts
        .iter()
        .map(|artifact| artifact.path.clone())
        .collect();
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    fs::create_dir_all(store.root().join("01-implement")).unwrap();
    fs::write(store.root().join("01-implement/output.json"), "{}\n").unwrap();
    fs::write(store.root().join("01-implement/valid.json"), "{}\n").unwrap();
    fs::write(store.root().join("01-implement/patch.patch"), "diff\n").unwrap();

    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let absolute_escape = outside.join("absolute.json");
    fs::write(&absolute_escape, "{}\n").unwrap();
    metadata.step_executions[0]
        .artifact_paths
        .push(absolute_escape.to_string());

    let symlink_escape_active = create_dir_symlink_if_supported(
        &outside,
        &store.root().join("01-implement").join("linked"),
    );
    if symlink_escape_active {
        fs::write(outside.join("linked.json"), "{}\n").unwrap();
        metadata.step_executions[0]
            .artifact_paths
            .push("01-implement/linked/linked.json".to_owned());
    }

    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };
    let entries = task_output_entries(&run, &BTreeSet::from(["exec:1".to_owned()]));
    let files = task_output_file_labels_and_paths(&entries);

    assert!(
        files
            .iter()
            .any(|(_, path)| path == "01-implement/output.json")
    );
    assert!(
        files
            .iter()
            .any(|(_, path)| path == "01-implement/valid.json")
    );
    assert!(
        !files
            .iter()
            .any(|(_, path)| path == "01-implement/missing.json")
    );
    assert!(
        files
            .iter()
            .any(|(_, path)| path == "01-implement/patch.patch")
    );
    assert!(!files.iter().any(|(_, path)| path.contains("..")));
    assert!(!files.iter().any(|(_, path)| path == "01-implement"));
    assert!(
        !files
            .iter()
            .any(|(_, path)| path == absolute_escape.as_str())
    );
    if symlink_escape_active {
        assert!(
            !files
                .iter()
                .any(|(_, path)| path == "01-implement/linked/linked.json")
        );
    }
}

#[test]
fn task_output_browser_preserves_legacy_conflict_resolution_artifact_labels() {
    let (_temp, root) = temp_root();
    let run = conflict_resolution_task_output_run(
        &root,
        &[
            ("01-review/output.json", "{\"verdict\":\"pass\"}\n"),
            (
                "02-review-conflict-resolution/worktree_refresh_git_apply.log",
                "artifact\n",
            ),
            (
                "02-review-conflict-resolution/worktree_refresh_conflict_resolution_prompt.md",
                "artifact\n",
            ),
            (
                "02-review-conflict-resolution/worktree_refresh_conflict_resolution_output.json",
                "artifact\n",
            ),
            ("02-review-conflict-resolution/transcript.md", "artifact\n"),
        ],
    );

    let entries = task_output_entries(
        &run,
        &BTreeSet::from(["exec:1".to_owned(), "exec:2".to_owned()]),
    );
    assert_eq!(
        task_output_folder_labels(&entries),
        vec![
            "Execution history",
            "01-review",
            "02-review-conflict-resolution"
        ]
    );
    let parent_entries = task_output_entries(&run, &BTreeSet::from(["exec:1".to_owned()]));
    let parent_files = task_output_file_labels_and_paths(&parent_entries);
    assert!(parent_files.contains(&("output.json".to_owned(), "01-review/output.json".to_owned())));
    assert!(
        !parent_files
            .iter()
            .any(|(_, path)| path.contains("conflict_resolution")
                || path.ends_with("worktree_refresh_git_apply.log"))
    );

    let resolver_entries = task_output_entries(&run, &BTreeSet::from(["exec:2".to_owned()]));
    let resolver_files = task_output_file_labels_and_paths(&resolver_entries);
    assert!(resolver_files.contains(&(
        "worktree_refresh_git_apply.log".to_owned(),
        "02-review-conflict-resolution/worktree_refresh_git_apply.log".to_owned(),
    )));
    assert!(resolver_files.contains(&(
        "worktree_refresh_conflict_resolution_prompt.md".to_owned(),
        "02-review-conflict-resolution/worktree_refresh_conflict_resolution_prompt.md".to_owned(),
    )));
    assert!(resolver_files.contains(&(
        "worktree_refresh_conflict_resolution_output.json".to_owned(),
        "02-review-conflict-resolution/worktree_refresh_conflict_resolution_output.json".to_owned(),
    )));
    assert!(resolver_files.contains(&(
        "transcript.md".to_owned(),
        "02-review-conflict-resolution/transcript.md".to_owned(),
    )));
}

#[test]
fn task_output_browser_renders_canonical_conflict_resolution_artifacts_once() {
    let (_temp, root) = temp_root();
    let run = conflict_resolution_task_output_run(
        &root,
        &[
            ("01-review/prompt.md", "parent prompt\n"),
            ("01-review/transcript.md", "parent transcript\n"),
            ("01-review/output.json", "{\"verdict\":\"pass\"}\n"),
            (
                "02-review-conflict-resolution/worktree_refresh_git_apply.log",
                "apply diagnostic\n",
            ),
            (
                "02-review-conflict-resolution/prompt.md",
                "resolver prompt\n",
            ),
            (
                "02-review-conflict-resolution/output.json",
                "{\"resolved\":true}\n",
            ),
            (
                "02-review-conflict-resolution/transcript.md",
                "resolver transcript\n",
            ),
        ],
    );
    let entries = task_output_entries(
        &run,
        &BTreeSet::from(["exec:1".to_owned(), "exec:2".to_owned()]),
    );
    assert_eq!(
        task_output_folder_labels(&entries),
        vec![
            "Execution history",
            "01-review",
            "02-review-conflict-resolution"
        ]
    );
    let files = task_output_file_labels_and_paths(&entries);
    let mut unique = files.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), files.len());
    let parent_files = files
        .iter()
        .filter(|(_, path)| path.starts_with("01-review/"))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        parent_files,
        vec![
            ("prompt.md".to_owned(), "01-review/prompt.md".to_owned()),
            (
                "transcript.md".to_owned(),
                "01-review/transcript.md".to_owned()
            ),
            ("output.json".to_owned(), "01-review/output.json".to_owned()),
        ]
    );
    let resolver_files = files
        .iter()
        .filter(|(_, path)| path.starts_with("02-review-conflict-resolution/"))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        resolver_files,
        vec![
            (
                "prompt.md".to_owned(),
                "02-review-conflict-resolution/prompt.md".to_owned()
            ),
            (
                "transcript.md".to_owned(),
                "02-review-conflict-resolution/transcript.md".to_owned()
            ),
            (
                "output.json".to_owned(),
                "02-review-conflict-resolution/output.json".to_owned()
            ),
            (
                "worktree_refresh_git_apply.log".to_owned(),
                "02-review-conflict-resolution/worktree_refresh_git_apply.log".to_owned()
            ),
        ]
    );
    let selected = default_task_output_selection_from_entries(&run, &entries);
    assert!(matches!(
        &entries[selected],
        TaskOutputEntry::File { label, path, .. }
            if label == "output.json"
                && path == "02-review-conflict-resolution/output.json"
    ));
}

#[test]
fn codex_session_notification_output_includes_command_output() {
    let command_delta = json!({"delta": "command output\n"});
    assert_eq!(
        codex_session_notification_output("item/commandExecution/outputDelta", &command_delta),
        Some("command output\n")
    );

    let process_output = json!({"output": "process output\n"});
    assert_eq!(
        codex_session_notification_output("process/outputDelta", &process_output),
        Some("process output\n")
    );

    let agent_delta = json!({"delta": "assistant text"});
    assert_eq!(
        codex_session_notification_output("item/agentMessage/delta", &agent_delta),
        Some("assistant text")
    );
    assert_eq!(
        codex_session_notification_output("turn/completed", &json!({})),
        None
    );
}

#[test]
fn workflow_transcript_selection_survives_live_to_file_and_added_rows() {
    let live = TaskOutputEntry::LiveTranscript {
        step_id: "plan".into(),
        path: Some("01-plan/transcript.md".into()),
    };
    let saved = |path: &str| TaskOutputEntry::File {
        step_id: "plan".into(),
        label: "transcript.md".into(),
        path: path.into(),
    };
    let entries = [
        saved("02-plan/transcript.md"),
        saved("01-plan/transcript.md"),
    ];
    assert_ne!(live.selection_key(), entries[0].selection_key());
    assert_eq!(live.selection_key(), entries[1].selection_key());
}

struct SteerableFixture {
    task_key: TaskKey,
    task_id: uuid::Uuid,
    turn: crate::workflow_steering::Turn,
    _events: mpsc::UnboundedReceiver<crate::harness_adapters::HarnessStreamEvent>,
}

impl SteerableFixture {
    fn seed_receipt(&mut self, app: &mut TuiApp, text: &str, status: crate::acp::Delivery) {
        let endpoint = app
            .active_tasks
            .get(&self.task_key)
            .expect("active task")
            .steering
            .as_ref()
            .expect("steering subscription")
            .borrow()
            .clone()
            .expect("published steering endpoint");
        let receipt = endpoint.text(text);
        let submitted = self
            .turn
            .try_recv()
            .expect("provider turn accepts the steering submission");
        self.turn.finish(submitted.id, status);
        app.workflow_steering.push_receipt_for_test(receipt);
    }
}

fn steerable_app(root: &Utf8Path, run: RecentTask) -> (TuiApp, SteerableFixture) {
    let task_id = run.metadata.id;
    let task_dir = run.task_dir.clone();
    let mut app = test_app(root.to_path_buf());
    app.recent_tasks = vec![run];
    let task_key = app.allocate_task_key();
    let mut active = ActiveTask::queued(
        task_id,
        task_dir,
        "test".to_owned(),
        Some("steerable task".to_owned()),
        None,
        HarnessTerminalSize::default(),
        true,
    );
    active.phase = crate::tui::scheduler::ActiveTaskPhase::Running;
    active.append_semantic_transcript_event(
        "ask",
        TranscriptEvent::agent("visible prompt\n".to_owned()),
    );
    let mut request = crate::workflow_steering::test_request(root, HarnessKind::Codex);
    let (subscription, events) = crate::workflow_steering::fixture(&mut request, task_id, root);
    let turn = crate::workflow_steering::Turn::open(&request, "session", "turn-1", None, true)
        .expect("steering turn opens");
    active.steering = Some(subscription);
    app.active_tasks.insert(task_key, active);
    (
        app,
        SteerableFixture {
            task_key,
            task_id,
            turn,
            _events: events,
        },
    )
}

fn steering_hit(
    app: &TuiApp,
    tab_id: u64,
    matches_action: impl Fn(SteeringAction) -> bool,
) -> Option<TaskOutputActionHit> {
    app.layout
        .task_output_action_hits
        .iter()
        .find(|hit| {
            hit.tab_id == tab_id
                && match hit.action {
                    TaskOutputAction::Steering(action) => matches_action(action),
                    _ => false,
                }
        })
        .copied()
}

fn active_tab_id(app: &TuiApp) -> u64 {
    app.tabs[app.active_tab].id
}

#[test]
fn steerable_task_tab_resolves_active_key_and_renders_steer() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::ActiveTask(_))),
        "fixture simulates a diagram launch with no ActiveTask tab"
    );

    app.open_task_tab(fixture.task_id);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(run)) if run.task_id == fixture.task_id
    ));
    let tab_id = active_tab_id(&app);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    assert_eq!(
        state.active_task_key, None,
        "Task tabs keep previewing transcript.md instead of the live buffer"
    );
    assert_eq!(state.steering_task_key, Some(fixture.task_key));
    assert!(matches!(
        state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { .. }
    ));

    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_some(),
        "rendered live transcript exposes Steer"
    );
}

#[test]
fn steerable_task_tab_previews_saved_transcript_without_live_scroll_state() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));

    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);
    let text = render_to_text(&mut app, 120, 40);

    assert!(
        text.contains("saved transcript"),
        "Task tab renders transcript.md, which keeps following the file: {text}"
    );
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_some(),
        "Steer stays available on the file preview"
    );
    app.scroll_task_transcript_by_id(tab_id, -1, 3);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        !app.transcript_fold_states.contains_key(&tab_id),
        "Task tabs never share the active task's live history paging"
    );
}

#[test]
fn default_output_selection_returns_reused_active_task_tab_to_following() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 2));
    let tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: Some(fixture.task_key),
        workflow_id: "test".to_owned(),
        task_id: Some(fixture.task_id),
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: true,
        follow_tail: true,
    }));
    if let Some(tab) = app.tabs.iter_mut().find(|tab| tab.id == tab_id)
        && let MainTabKind::ActiveTask(run) = &mut tab.kind
    {
        run.output.expanded_folders.insert("exec:1".to_owned());
    }

    app.open_task_execution_output(fixture.task_id, None);

    assert_eq!(active_tab_id(&app), tab_id);
    let tab = app
        .tabs
        .iter()
        .find(|tab| tab.id == tab_id)
        .expect("active tab");
    let MainTabKind::ActiveTask(run) = &tab.kind else {
        panic!("tab stays an ActiveTask tab");
    };
    assert!(
        !run.output_selection_locked,
        "default selection keeps following new executions"
    );
    assert!(run.output.expanded_folders.is_empty());
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state after default selection");
    assert!(!state.expanded_steps.contains("exec:1"));
}

#[test]
fn steerable_dashboard_task_tab_supports_key_click_and_recovery() {
    let (_temp, root) = temp_root();
    let (mut app, mut fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let (app_tx, log_tx) = test_channels();

    let tab_id = app
        .open_dashboard_task_output_tab(fixture.task_id)
        .expect("dashboard task tab opens");
    let _ = render_to_text(&mut app, 120, 40);
    let _steer = steering_hit(&app, tab_id, |action| {
        matches!(action, SteeringAction::Open(_))
    })
    .expect("Steer hit is rendered");

    app.handle_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Send).is_some(),
        "S shortcut opens the steering editor"
    );
    app.workflow_steering.dismiss(tab_id);

    let _ = render_to_text(&mut app, 120, 40);
    let steer = steering_hit(&app, tab_id, |action| {
        matches!(action, SteeringAction::Open(_))
    })
    .expect("Steer hit is rendered again after dismissing the editor");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            steer.area.x,
            steer.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Send).is_some(),
        "clicking Steer opens the steering editor"
    );
    app.workflow_steering.dismiss(tab_id);

    fixture.seed_receipt(&mut app, "correction", crate::acp::Delivery::NotSent);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Recover).is_some(),
        "recoverable receipt exposes Recover"
    );
    app.handle_key(ctrl_key('r'), &app_tx, &log_tx).unwrap();
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Restore).is_some(),
        "Ctrl+R opens steering recovery"
    );
}

#[test]
fn steerable_task_tab_loses_steering_when_active_task_removed() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));

    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_some()
    );

    app.active_tasks.remove(&fixture.task_key);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state after removal");
    assert_eq!(state.active_task_key, None);
    assert_eq!(state.steering_task_key, None);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_none(),
        "removed active task renders no Steer hit"
    );
}

#[test]
fn completed_task_tab_keeps_static_transcript_without_steering() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let run = write_steerable_task(&root, false, 1);
    let task_id = run.metadata.id;
    app.recent_tasks = vec![run];

    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("completed task output state");
    assert_eq!(state.active_task_key, None);
    assert_eq!(state.steering_task_key, None);
    assert!(matches!(
        &state.entries[state.selected_output],
        TaskOutputEntry::File { label, .. } if label.as_str() == "transcript.md"
    ));
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_none(),
        "completed task renders no Steer hit"
    );
}

#[test]
fn dashboard_output_reuses_existing_active_task_tab() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: Some(fixture.task_key),
        workflow_id: "test".to_owned(),
        task_id: Some(fixture.task_id),
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: false,
        follow_tail: true,
    }));
    if let Some(active) = app.active_tasks.get_mut(&fixture.task_key) {
        active.tab_id = Some(tab_id);
    }
    let tabs_before = app.tabs.len();

    let returned = app.open_dashboard_task_output_tab(fixture.task_id);

    assert_eq!(returned, Some(tab_id));
    assert_eq!(active_tab_id(&app), tab_id);
    assert_eq!(
        app.tabs.len(),
        tabs_before,
        "no duplicate Task tab is added"
    );
    assert!(
        !app.tabs.iter().any(
            |tab| matches!(&tab.kind, MainTabKind::Task(run) if run.task_id == fixture.task_id)
        )
    );
}

#[test]
fn step_output_targeting_locks_selection_on_reused_active_task_tab() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 2));
    let tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: Some(fixture.task_key),
        workflow_id: "test".to_owned(),
        task_id: Some(fixture.task_id),
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: false,
        follow_tail: true,
    }));
    if let Some(tab) = app.tabs.iter_mut().find(|tab| tab.id == tab_id)
        && let MainTabKind::ActiveTask(run) = &mut tab.kind
    {
        run.output.selected = 0;
        run.output.content_scroll = 5;
    }

    app.open_task_execution_output(fixture.task_id, Some(1));

    assert_eq!(active_tab_id(&app), tab_id);
    {
        let tab = app
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .expect("active tab");
        let MainTabKind::ActiveTask(run) = &tab.kind else {
            panic!("tab stays an ActiveTask tab");
        };
        assert!(
            run.output_selection_locked,
            "execution targeting locks selection"
        );
        assert!(run.output.expanded_folders.contains("exec:1"));
        assert_eq!(
            run.output.content_scroll, 0,
            "selection change resets scroll"
        );
    }
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state after execution targeting");
    assert!(state.expanded_steps.contains("exec:1"));
    assert!(matches!(
        &state.entries[state.selected_output],
        TaskOutputEntry::File { label, path, .. }
            if label.as_str() == "transcript.md" && path.as_str() == "01-ask/transcript.md"
    ));

    let selected_before = state.selected_output;
    let returned = app.open_dashboard_task_output_tab(fixture.task_id);
    assert_eq!(
        returned,
        Some(tab_id),
        "plain dashboard open reuses the tab"
    );
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state after plain reuse");
    assert_eq!(state.selected_output, selected_before);
    assert!(state.expanded_steps.contains("exec:1"));

    app.open_dashboard_task_step_output_tab(fixture.task_id, "ask");
    {
        let tab = app
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .expect("active tab");
        let MainTabKind::ActiveTask(run) = &tab.kind else {
            panic!("tab stays an ActiveTask tab");
        };
        assert!(run.output_selection_locked);
        assert!(run.output.expanded_folders.contains("exec:2"));
    }
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state after step targeting");
    assert!(state.expanded_steps.contains("exec:2"));
    assert!(matches!(
        &state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { step_id, path }
            if step_id.as_str() == "ask"
                && path.as_deref() == Some("02-ask/transcript.md")
    ));
    let _ = render_to_text(&mut app, 120, 40);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state survives render");
    assert!(matches!(
        state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { .. }
    ));
}
