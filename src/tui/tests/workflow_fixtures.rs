use super::*;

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
