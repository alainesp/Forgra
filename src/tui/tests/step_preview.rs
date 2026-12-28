mod history;
mod implementation;
mod plan;
mod review;
mod tests_preview;
mod usage;

use super::*;
use crate::artifacts::{Difficulty, PlanClassification};
use crate::tui::model_execution;
use crate::workflows::types::HarnessRole;

fn classification(rating: Difficulty) -> PlanClassification {
    PlanClassification::Classified {
        difficulty: rating,
        reason: "Several subsystems.\nTest recovery carefully.".into(),
    }
}

fn click_step(app: &mut TuiApp, scope: TaskDetailHitScope, card: TaskCardSelection) {
    render_to_text(app, 160, 44);
    let hit = main_hit_with_scope(
        app,
        scope,
        |kind| matches!(kind, MainContentHitKind::DashboardStepOutput { selection, step_index: 0 } if *selection == card),
    );
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        hit.area.x,
        hit.area.y,
    ));
    assert_eq!(
        app.current_visible_modal_dialog(),
        Some(VisibleModalDialog::CompletionResult)
    );
}

fn recorded_request() -> crate::artifacts::ModelRequest {
    use crate::artifacts::{
        HarnessInvocationStatus, ModelRequest, ModelSelection, SelectionEvidence,
        SelectionOrigin::Profile,
    };
    ModelRequest {
        owner: 1,
        index: 1,
        status: HarnessInvocationStatus::Completed,
        selection: ModelSelection {
            disabled: false,
            step: "plan".into(),
            role: Some(HarnessRole::WorkflowPlan),
            plan: None,
            difficulty: None,
            manual: false,
            harness: HarnessKind::Codex,
            model: Some("gpt-6.3-astra".into()),
            effort: Some("high".into()),
            provider_origin: Profile,
            model_origin: Profile,
            effort_origin: Profile,
            fallback: None,
            rework: None,
        },
        evidence: Some(SelectionEvidence {
            provider: Some(crate::workflows::types::HarnessKind::Codex),
            model: Some("GPT 6.3 Astra".into()),
            effort: Some("medium".into()),
            backend: Some("openai".into()),
            thread_default: Some("thread-model".into()),
            ..Default::default()
        }),
    }
}

fn failed_tests_result() -> serde_json::Value {
    json!({
        "passed": false,
        "summary": "workflow tests failed",
        "commands": [
            {
                "command": ["cargo", "fmt", "--check"],
                "status_code": 0,
                "success": true,
                "stdout": "hidden fmt stdout",
                "stderr": "hidden fmt stderr"
            },
            {
                "command": ["cargo", "test"],
                "status_code": 1,
                "success": false,
                "stdout": "hidden test stdout",
                "stderr": "hidden test stderr"
            }
        ]
    })
}

fn attach_run_tests_step(root: &Utf8Path, run: &mut RecentTask, step_id: &str) {
    let step = Step::tool::<RunTestsResult>(
        step_id,
        ToolSpec::RunTests {
            commands: Vec::new(),
        },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    run.metadata
        .set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    let store = ArtifactStore::find_from(root, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    run.metadata = store.read_metadata().unwrap();
}

fn waiting_tests_checkpoint_task(root: &Utf8Path, step_id: &str) -> RecentTask {
    let prompt = "Workflow tests failed. Continue to accept the failed tests artifact, retry/rework, or stop the task.";
    let mut run = waiting_question_task_with_id(
        root,
        None,
        "checkpoint",
        step_id,
        prompt,
        UserQuestionPresentation::Checkpoint {
            step: step_id.to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    attach_run_tests_step(root, &mut run, step_id);
    write_json(step_artifact_path(&run, step_id), &failed_tests_result()).unwrap();
    run
}

fn assert_structured_tests_checkpoint(text: &str, title: &str) {
    assert!(text.contains(title), "{text}");
    assert!(!text.contains("Workflow Checkpoint"), "{text}");
    assert!(text.contains("Failed"), "{text}");
    assert!(text.contains("workflow tests failed"), "{text}");
    assert!(text.contains("Passed (exit 0)"), "{text}");
    assert!(text.contains("cargo fmt --check"), "{text}");
    assert!(text.contains("Failed (exit 1)"), "{text}");
    assert!(text.contains("cargo test"), "{text}");
    assert!(!text.contains("\"passed\""), "{text}");
    assert!(!text.contains("\"summary\""), "{text}");
    assert!(!text.contains("hidden fmt stdout"), "{text}");
    assert!(!text.contains("hidden test stderr"), "{text}");
    assert!(text.contains("[ Continue ]"), "{text}");
    assert!(text.contains("[ Retry ]"), "{text}");
    assert!(text.contains("[ Stop ]"), "{text}");
}

fn file_click(app: &mut TuiApp, x: u16, y: u16) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse_event(mouse(kind, x, y));
    }
}
