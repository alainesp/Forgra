use super::*;
use crate::artifacts::{ReviewSession, ReviewSessionPhase, ReviewSessionSubmission};
use crate::harness_config::default_profile_for_role;
use uuid::Uuid;

fn record(metadata: &mut TaskMetadata, id: &str, seconds: i64, status: StepStatus) -> u32 {
    let start =
        OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(metadata.step_executions.len() as i64);
    let end = start + time::Duration::seconds(seconds);
    let step = metadata.step_mut(id).unwrap();
    step.attempts += 1;
    step.status = status;
    step.started_at = Some(start);
    step.completed_at = (status == StepStatus::Completed).then_some(end);
    let attempt = step.attempts;
    let sequence = metadata.record_step_execution_start(id, attempt, start);
    if status == StepStatus::Completed {
        metadata.complete_step_execution(sequence, end);
    }
    metadata.updated_at = end;
    sequence
}

fn edit(metadata: &mut TaskMetadata, provider: HarnessKind) {
    let session = ReviewSession {
        execution: metadata.latest_step_execution("review").unwrap().sequence,
        id: "saved-review".into(),
        cwd: metadata.target.clone(),
        harness: provider,
        options: Default::default(),
        implement: Box::new(default_profile_for_role(HarnessRole::WorkflowImplement)),
    };
    metadata.review_session = Some(session.clone());
    metadata.review_submission = Some(ReviewSessionSubmission {
        review_step: "review".into(),
        implement_step: "implement".into(),
        session,
        selected_indices: vec![0],
        note: String::new(),
        feedback: "fix it".into(),
        after_answer: 0,
        phase: ReviewSessionPhase::Editing,
    });
    for step in &mut metadata.steps {
        step.reset_for_retry();
    }
}

fn interrupted(root: &Utf8Path, provider: HarnessKind) -> (ArtifactStore, TaskMetadata) {
    let graph = WorkflowGraph::new(vec![
        Step::harness::<ImplementationResult>(
            "implement",
            HarnessKind::FakeCodex,
            "implement",
            vec![],
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap(),
        workflow_single_lane_test_graph()
            .step("tests")
            .unwrap()
            .clone(),
        Step::harness::<crate::workflows::types::ReviewResult>(
            "review",
            provider,
            "review",
            vec!["implement".into(), "tests".into()],
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap(),
    ])
    .unwrap();
    let mut metadata = TaskMetadata::new("f380ad5c", root.to_owned(), None, TaskKind::Workflow, 1);
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    metadata.graph = Some(graph);
    for _ in 0..9 {
        record(&mut metadata, "implement", 3, StepStatus::Completed);
    }
    record(&mut metadata, "tests", 2, StepStatus::Completed);
    record(&mut metadata, "review", 11, StepStatus::Completed);
    edit(&mut metadata, provider);
    metadata.status = TaskStatus::Stopped;
    assert_eq!(
        record(&mut metadata, "implement", 7, StepStatus::Running),
        12
    );
    let store = ArtifactStore::create(root, &metadata).unwrap();
    for execution in &metadata.step_executions {
        let dir = store.root().join(&execution.execution_dir);
        fs::create_dir_all(&dir).unwrap();
        if execution.sequence == 12 {
            fs::write(dir.join("transcript.md"), "editing findings").unwrap();
        } else {
            fs::write(
                dir.join("output.json"),
                format!("result {}", execution.sequence),
            )
            .unwrap();
        }
        if execution.step_id != "tests" {
            let mut audit = dashboard_harness_invocation_audit(
                &execution.step_id,
                1,
                HarnessInvocationStatus::Completed,
                "gpt-5.3-codex",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..Default::default()
                },
            );
            audit.attempt = execution.attempt;
            write_json(dir.join("harness-invocations.json"), &[audit]).unwrap();
        }
    }
    (store, metadata)
}

fn click(app: &mut TuiApp, task_id: Uuid, index: usize, width: u16) -> String {
    show_dashboard_for_modal(app);
    let frame = render_to_text(app, width, 38);
    if width == 44 {
        assert!(frame.contains(REVIEW_REWORK), "{frame}");
    }
    let hit = main_hit(app, |kind| {
        matches!(kind, MainContentHitKind::DashboardStepOutput {
        selection: TaskCardSelection::Recent(id), step_index
    } if *id == task_id && *step_index == index)
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    render_to_text(app, 160, 60)
}

#[test]
fn review_session_interrupted_execution_12_restart_retry_and_fresh_review() {
    let (_temp, root) = temp_root();
    let (store, mut metadata) = interrupted(&root, HarnessKind::Codex);
    let id = metadata.id;
    let mut app = test_app(root.clone());
    app.icon_mode = IconMode::Ascii;
    app.side_panel_visible = false;
    let run = app.recent_task(id).unwrap();
    let view = ReviewPresentation::new(&run.metadata);
    assert_eq!(
        view.state(run.metadata.step("implement").unwrap()),
        (StepStatus::Completed, 9)
    );
    assert_eq!(
        view.state(run.metadata.step("tests").unwrap()),
        (StepStatus::Pending, 1)
    );
    assert_eq!(
        view.state(run.metadata.step("review").unwrap()),
        (StepStatus::Running, 1)
    );
    let metrics = |app: &TuiApp, step: &str| {
        let run = app.recent_task(id).unwrap();
        let view = ReviewPresentation::new(&run.metadata);
        let (ms, cost) = view.metrics(app, step, run.metadata.updated_at);
        (ms.unwrap(), cost.unwrap().amount().unwrap())
    };
    assert_eq!(metrics(&app, "implement"), (27_000, 15.75));
    assert_eq!(metrics(&app, "review"), (7_000, 1.75));
    assert_eq!(app.dashboard_task_projections[&id].cost.known_usd, 19.25);
    let frame = render_to_text_after_dashboard(&mut app);
    for expected in [
        "+ implement",
        "R tests",
        "|| Review rework",
        "27s",
        "7s",
        "$15.75",
        "$1.75",
    ] {
        assert!(frame.contains(expected), "{expected}: {frame}");
    }
    let frame = click(&mut app, id, 2, 44);
    assert!(
        frame.contains("Review rework/transcript.md") && frame.contains("editing findings"),
        "{frame}"
    );
    drop(app);
    let mut app = test_app(root);
    app.icon_mode = IconMode::Ascii;
    let frame = click(&mut app, id, 0, 140);
    assert!(frame.contains("result 9"), "{frame}");

    metadata.complete_step_execution(12, metadata.updated_at);
    metadata.status = TaskStatus::Running;
    let retry = record(&mut metadata, "implement", 5, StepStatus::Running);
    store.replace_metadata(&metadata).unwrap();
    store.write_prompt("implement", "reviewer edit").unwrap();
    app.refresh_tasks();
    app.open_dashboard_step_output(TaskCardSelection::Recent(id), 2);
    let frame = render_to_text(&mut app, 160, 60);
    assert!(frame.contains("Review rework/transcript.md"), "{frame}");
    let tab = app.active_pane_tab_id().unwrap();
    let state = app.task_output_state_for_tab(tab).unwrap();
    assert!(matches!(&state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { step_id, path: Some(path), .. }
            if step_id == "implement" && path == "13-review-rework/transcript.md"));

    metadata.step_mut("implement").unwrap().status = StepStatus::Completed;
    metadata.complete_step_execution(retry, metadata.updated_at);
    metadata.review_submission = None;
    record(&mut metadata, "tests", 3, StepStatus::Running);
    fs::write(
        store.root().join("13-review-rework/output.json"),
        "fixed findings",
    )
    .unwrap();
    store.replace_metadata(&metadata).unwrap();
    app.refresh_tasks();
    assert_eq!(metrics(&app, "implement"), (27_000, 15.75));
    assert_eq!(metrics(&app, "review"), (23_000, 3.50));
    let frame = render_to_text_after_dashboard(&mut app);
    assert!(
        frame.contains("R review") && frame.contains("$3.50+") && !frame.contains(REVIEW_REWORK),
        "{frame}"
    );
    app.open_dashboard_step_output(TaskCardSelection::Recent(id), 2);
    let frame = render_to_text(&mut app, 160, 60);
    assert!(
        frame.contains("Review rework/output.json") && frame.contains("fixed findings"),
        "{frame}"
    );
    assert_eq!(
        fs::read_to_string(store.root().join("11-review/output.json")).unwrap(),
        "result 11"
    );
    metadata.step_mut("tests").unwrap().status = StepStatus::Completed;
    let fresh = record(&mut metadata, "review", 4, StepStatus::Running);
    store.replace_metadata(&metadata).unwrap();
    store.write_prompt("review", "look again").unwrap();
    app.refresh_tasks();
    app.open_dashboard_step_output(TaskCardSelection::Recent(id), 2);
    let frame = render_to_text(&mut app, 160, 60);
    assert!(!frame.contains("fixed findings"));
    let tab = app.active_pane_tab_id().unwrap();
    assert_eq!(
        app.task_output_state_for_tab(tab).unwrap().expanded_steps,
        BTreeSet::from([format!("exec:{fresh}")])
    );
}

fn render_to_text_after_dashboard(app: &mut TuiApp) -> String {
    show_dashboard_for_modal(app);
    render_to_text(app, 140, 72)
}

#[test]
fn review_session_live_acp_replaces_only_edit_and_survives_clarification() {
    use crate::acp::live_usage::{InvocationKey, LiveSegment};
    let (_temp, root) = temp_root();
    let (store, mut metadata) = interrupted(&root, HarnessKind::Antigravity);
    let mut app = test_app(root);
    let id = metadata.id;
    metadata.set_status(TaskStatus::WaitingForUser);
    metadata
        .step_mut("implement")
        .unwrap()
        .mark_waiting_for_user();
    store.replace_metadata(&metadata).unwrap();
    let mut audit = dashboard_harness_invocation_audit(
        "implement",
        1,
        HarnessInvocationStatus::Running,
        "Gemini 4 Neon",
        StepUsageMetrics {
            tokens_read: 20_000,
            ..Default::default()
        },
    );
    audit.harness = HarnessKind::Antigravity;
    audit.attempt = 10;
    audit.actual = None;
    store
        .write_harness_invocations("implement", &[audit.clone()])
        .unwrap();
    app.refresh_tasks();
    let registration = app.live_acp_usage.register(
        InvocationKey {
            task: id,
            step: "implement".into(),
            execution: 12,
            invocation: 1,
        },
        None,
    );
    registration.handle.lock().prompts.insert(
        1,
        vec![LiveSegment {
            model: Some("Gemini 4 Neon".into()),
            input_chars: 160_000,
            ..Default::default()
        }],
    );
    app.refresh_live_costs();
    let frame = render_to_text_after_dashboard(&mut app);
    for expected in ["? Review rework", "≈$0.12", "≈$17.62", "$15.75"] {
        assert!(frame.contains(expected), "{expected}: {frame}");
    }
    audit.status = HarnessInvocationStatus::Completed;
    store
        .write_harness_invocations("implement", &[audit])
        .unwrap();
    app.refresh_tasks();
    assert!(app.live_execution_costs.is_empty());
    assert!((app.dashboard_task_projections[&id].cost.known_usd - 17.56).abs() < 1e-9);
}

#[test]
fn review_session_multiple_cycles_and_ordinary_implement_handoff() {
    let (_temp, root) = temp_root();
    let (_, mut metadata) = interrupted(&root, HarnessKind::Codex);
    metadata.review_submission = None;
    record(&mut metadata, "implement", 6, StepStatus::Completed);
    record(&mut metadata, "tests", 1, StepStatus::Completed);
    record(&mut metadata, "review", 3, StepStatus::Completed);
    edit(&mut metadata, HarnessKind::Antigravity);
    record(&mut metadata, "implement", 4, StepStatus::Failed);
    record(&mut metadata, "implement", 5, StepStatus::Completed);
    let sequences = |metadata: &TaskMetadata, id: &str| {
        ReviewPresentation::new(metadata)
            .executions(id)
            .map(|e| e.sequence)
            .collect::<Vec<_>>()
    };
    assert_eq!(sequences(&metadata, "review"), [16, 17]);
    assert_eq!(sequences(&metadata, "implement").last(), Some(&13));
    metadata.review_submission = None;
    metadata.review_session = None;
    assert_eq!(sequences(&metadata, "review"), [11, 12, 15, 16, 17]);
    record(&mut metadata, "implement", 3, StepStatus::Running);
    let view = ReviewPresentation::new(&metadata);
    assert_eq!(
        view.state(metadata.step("implement").unwrap()),
        (StepStatus::Running, 11)
    );
    assert_eq!(sequences(&metadata, "implement").last(), Some(&18));
}

#[test]
fn review_session_live_tab_failure_details_and_archived_artifacts() {
    let (_temp, root) = temp_root();
    let (store, mut metadata) = interrupted(&root, HarnessKind::Codex);
    let id = metadata.id;
    let mut app = test_app(root);
    let (key, tab) = seed_active_task_tab(&mut app, "f380ad5c");
    metadata.status = TaskStatus::Running;
    let run = RecentTask {
        metadata: metadata.clone(),
        task_dir: store.root().to_owned(),
    };
    attach_active_task_tab_to_recent_task(&mut app, key, run);
    show_dashboard_for_modal(&mut app);
    app.open_dashboard_step_output(TaskCardSelection::Active(key), 2);
    assert_eq!(app.active_pane_tab_id(), Some(tab));
    let state = app.task_output_state_for_tab(tab).unwrap();
    assert_eq!(state.active_task_key, Some(key));
    assert!(matches!(&state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { step_id, review_rework: true, .. } if step_id == "implement"));
    app.active_tasks.remove(&key);
    metadata.status = TaskStatus::Failed;
    metadata
        .step_mut("implement")
        .unwrap()
        .mark_failed("edit failed".into());
    store.replace_metadata(&metadata).unwrap();
    app.refresh_tasks();
    let run = app.recent_task(id).unwrap();
    let original = selected_step_artifact_text_for(run, 0, Some(&app));
    let edit = selected_step_artifact_text_for(run, 2, Some(&app));
    assert!(
        original.contains("result 9") && !original.contains("edit failed"),
        "{original}"
    );
    assert!(
        edit.contains("step: Review rework") && edit.contains("edit failed"),
        "{edit}"
    );
    app.enqueue_step_failure_dialog_for_task(id);
    let failure = app.pending_step_failure_dialog().unwrap();
    assert_eq!(failure.step_id, "implement");
    assert!(failure.reason.contains(REVIEW_REWORK));
    app.step_failure_dialogs.clear();

    metadata.review_submission = None;
    metadata.status = TaskStatus::Completed;
    metadata.complete_step_execution(12, metadata.updated_at);
    for step in &mut metadata.steps {
        step.status = StepStatus::Completed;
        step.error = None;
    }
    store.replace_metadata(&metadata).unwrap();
    app.refresh_tasks();
    app.recent_tasks[0].metadata.updated_at = OffsetDateTime::now_utc() - time::Duration::hours(2);
    app.dashboard_max_age_hours = 1;
    app.dashboard_max_age_hours_config = Some(1);
    app.open_core_tab(MainView::ArchivedTasks);
    let frame = render_to_text(&mut app, 140, 38);
    assert!(
        frame.contains("$15.75") && frame.contains("$3.50"),
        "{frame}"
    );
    app.open_archived_step_output(TaskCardSelection::Recent(id), 2);
    let frame = render_to_text(&mut app, 160, 60);
    assert!(frame.contains("Review rework/transcript.md"), "{frame}");
}
