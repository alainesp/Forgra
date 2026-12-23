use super::*;

pub(super) fn composer_workflow_preview_content_width_for_test(
    graph: &WorkflowGraph,
    layout: &ComposerWorkflowGraphLayout,
) -> usize {
    let mut width = layout.layout.width;
    if let Some(icon) = composer_workflow_final_automation_icon(graph, layout) {
        width = width.max(icon.x.saturating_add(icon.width));
    }
    width
}

pub(super) fn composer_workflow_preview_strip_text(app: &TuiApp, text: &str) -> String {
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    (preview.y..preview.y.saturating_add(preview.height))
        .map(|y| lines[y as usize])
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn terminal_width_for_composer_workflow_preview_content(
    app: &mut TuiApp,
    content_width: usize,
) -> u16 {
    const CALIBRATION_WIDTH: u16 = 260;
    render_to_text(app, CALIBRATION_WIDTH, 30);
    let preview = app.layout.composer_workflow_preview_area.unwrap();
    let non_preview_width =
        usize::from(CALIBRATION_WIDTH).saturating_sub(usize::from(preview.width));
    content_width
        .saturating_add(non_preview_width)
        .min(usize::from(u16::MAX)) as u16
}

pub(super) fn workflow_composer_density_vector(
    graph: &WorkflowGraph,
    default: ComposerWorkflowLabelDensity,
    overrides: &[(&str, ComposerWorkflowLabelDensity)],
) -> Vec<ComposerWorkflowLabelDensity> {
    let mut densities = vec![default; graph.steps().len()];
    for (step_id, density) in overrides {
        let index = graph
            .steps()
            .iter()
            .position(|step| step.id == *step_id)
            .unwrap();
        densities[index] = *density;
    }
    densities
}

pub(super) fn set_manual_workflow_step_profile(
    app: &mut TuiApp,
    workflow_id: &str,
    step_id: &str,
    harness: HarnessKind,
    model: &str,
    effort: &str,
) {
    app.update_workflow_node_override(workflow_id, step_id, |node| {
        node.role_selection = Some(crate::task_options::RoleSelection::Manual);
        node.follow_opencode_role = false;
        node.harness = Some(harness);
        node.model = Some(model.to_owned());
        node.effort = Some(effort.to_owned());
    });
}

pub(super) fn expand_workflow_collapsible_steps(app: &mut TuiApp) {
    app.replan_expanded = true;
    app.refactor_expanded = true;
}

pub(super) fn click_live_icon(app: &mut TuiApp, id: &str) {
    let hit = {
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            render_to_text(app, 260, 30);
        }
        composer_workflow_field_hit(app, id, ComposerWorkflowField::Automation)
    };
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
}

pub(super) fn workflow_render_test_graph() -> crate::workflows::types::WorkflowGraph {
    use crate::workflows::types::{
        GateResult, ImplementationResult, PermissionPosture, ReviewResultV3, Step, WorkflowGraph,
    };

    WorkflowGraph::new(vec![
        Step::harness::<GateResult>(
            "plan",
            HarnessKind::FakeCodex,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap(),
        Step::harness::<ImplementationResult>(
            "implement",
            HarnessKind::FakeCodex,
            "implement",
            vec!["plan".to_owned()],
            StepMode::Mutating,
            Duration::from_secs(1),
            PermissionPosture::WorkspaceWrite,
        )
        .unwrap(),
        Step::harness::<ReviewResultV3>(
            "review",
            HarnessKind::FakeCodex,
            "review",
            vec!["plan".to_owned(), "implement".to_owned()],
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap(),
    ])
    .unwrap()
}

pub(super) fn plan_approval_test_graph() -> crate::workflows::types::WorkflowGraph {
    use crate::workflows::types::{PermissionPosture, Step, WorkflowGraph};

    WorkflowGraph::new(vec![
        Step::harness_markdown(
            "plan",
            HarnessKind::FakeCodex,
            "plan",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap()
        .with_harness_role(HarnessRole::WorkflowPlan),
    ])
    .unwrap()
}

pub(super) fn seed_plan_approval_run(root: &Utf8Path, plan: &str) -> TaskMetadata {
    let mut metadata = TaskMetadata::new(
        "checkpoint",
        root.to_path_buf(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.set_test_graph(plan_approval_test_graph());
    metadata.status = TaskStatus::WaitingForUser;
    metadata.steps = vec![StepTaskMetadata {
        id: "plan".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::WaitingForUser,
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
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store.write_markdown_artifact("plan", plan).unwrap();
    store
        .write_question(
            "plan",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "plan",
                "question": "Step completed. Continue, retry, or stop the workflow.",
                "presentation": {"kind": "plan_approval", "plan_step": "plan"},
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    metadata
}

pub(super) fn seed_review_approval_run(
    root: &Utf8Path,
    review_artifact: serde_json::Value,
) -> RecentTask {
    let mut run = reworkable_review_blocked_task(root);
    run.metadata
        .runtime_options
        .get_or_insert_default()
        .review_minimum = crate::workflows::types::ReviewMinimum::Low;
    run.metadata.set_status(TaskStatus::WaitingForUser);
    run.metadata
        .step_mut("review")
        .unwrap()
        .mark_waiting_for_user();
    let store = ArtifactStore::find_from(root, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    write_review_artifact(&run, review_artifact);
    run
}

pub(super) fn workflow_branching_test_graph() -> crate::workflows::types::WorkflowGraph {
    use crate::workflows::types::{RunTestsResult, Step, ToolSpec, WorkflowGraph};

    WorkflowGraph::new(vec![
        Step::tool::<RunTestsResult>(
            "start",
            ToolSpec::RunTests {
                commands: Vec::new(),
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap()
        .with_description("x"),
        Step::tool::<RunTestsResult>(
            "left",
            ToolSpec::RunTests {
                commands: Vec::new(),
            },
            vec!["start".to_owned()],
            StepMode::ReadOnly,
        )
        .unwrap()
        .with_description("x"),
        Step::tool::<RunTestsResult>(
            "right",
            ToolSpec::RunTests {
                commands: Vec::new(),
            },
            vec!["start".to_owned()],
            StepMode::ReadOnly,
        )
        .unwrap()
        .with_description("x"),
        Step::tool::<RunTestsResult>(
            "join",
            ToolSpec::RunTests {
                commands: Vec::new(),
            },
            vec!["left".to_owned(), "right".to_owned()],
            StepMode::ReadOnly,
        )
        .unwrap()
        .with_description("x"),
    ])
    .unwrap()
}
