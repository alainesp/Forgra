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

fn xhigh_classification(score: u8) -> PlanClassification {
    let (implementation_complexity, verification_difficulty) = match score {
        9 => (1, 2),
        10 => (2, 2),
        _ => panic!("expected an xHigh score"),
    };
    crate::artifacts::Assessment::parse(&serde_json::json!({
        "difficulty": score,
        "architectural_interactions": 3,
        "implementation_complexity": implementation_complexity,
        "defect_risk": 2,
        "verification_difficulty": verification_difficulty,
        "material_risks": [],
        "reason": "Several subsystems. Test recovery carefully."
    }))
    .unwrap()
}

fn click_title(app: &mut TuiApp, area: Rect, label: &str) {
    let x = area.right() - 1 - label.chars().count() as u16;
    app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, area.y));
}

const FORECAST_MARKDOWN: &str = "| Step | Provider | Model | Effort | Profile |\n|---|---|---|---|---|\n| Implement | Codex | Astra 6.3 | High | 4–6 |";

fn assert_forecast(buffer: &Buffer, color: Color, stacked: bool) {
    let header = "Step       Provider  Model      Effort  Profile";
    let row = "Implement  Codex     Astra 6.3  High    4–6";
    let first = if stacked { "Step: Implement" } else { header };
    let (x, y) =
        text_position(buffer, first).unwrap_or_else(|| panic!("{}", buffer_to_text(buffer)));
    let check = |y, text: &str, bold: usize| {
        assert_eq!(
            buffer_row_text(buffer, y, x, crate::tui::display_width(text) as u16),
            text
        );
        for (i, c) in text.char_indices() {
            if c != ' ' {
                let cell = &buffer[(x + i as u16, y)];
                assert_eq!(cell.fg, color);
                assert_eq!(cell.modifier.contains(Modifier::BOLD), i < bold, "{text}");
            }
        }
    };
    if stacked {
        for (i, field) in [
            "Step: Implement",
            "Provider: Codex",
            "Model: Astra 6.3",
            "Effort: High",
            "Profile: 4–6",
        ]
        .into_iter()
        .enumerate()
        {
            check(y + i as u16, field, field.find(':').unwrap() + 1);
        }
    } else {
        check(y, header, header.len());
        check(y + 1, row, 0);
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

fn history_view(app: &TuiApp) -> &TaskOutputViewState {
    let Some(MainTabKind::Task(task)) = active_tab_kind(app) else {
        panic!()
    };
    &task.output
}

fn tests_preview(root: &Utf8Path, result: serde_json::Value) -> CompletionResultDialog {
    let (mut run, _) =
        single_artifact_recent_task(root, "verify", "output.json", &result.to_string());
    attach_run_tests_step(root, &mut run, "verify");
    CompletionResultDialog::for_step(
        &run,
        "verify",
        run.metadata.latest_step_execution("verify"),
        Some(TaskCardDialogOwner {
            scope: TaskDetailHitScope::Dashboard,
            selection: TaskCardSelection::Recent(run.metadata.id),
        }),
    )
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

fn waiting_reworkable_tests_checkpoint(root: &Utf8Path) -> (RecentTask, ArtifactStore) {
    let run = reworkable_tests_blocked_task(root);
    let store = ArtifactStore::find_from(root, run.metadata.id).unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata.status = TaskStatus::WaitingForUser;
    metadata.step_mut("tests").unwrap().status = StepStatus::WaitingForUser;
    metadata.step_mut("tests").unwrap().error = None;
    store.replace_metadata(&metadata).unwrap();
    let metadata = store.read_metadata().unwrap();
    (
        RecentTask {
            task_dir: store.root().to_path_buf(),
            metadata,
        },
        store,
    )
}

fn review_preview_task(
    root: &Utf8Path,
    minimum: crate::workflows::types::ReviewMinimum,
    blockers: serde_json::Value,
) -> RecentTask {
    let (mut run, _) = single_artifact_recent_task(
        root,
        "review",
        "output.json",
        &json!({ "blockers": blockers }).to_string(),
    );
    run.metadata
        .runtime_options
        .get_or_insert_default()
        .review_minimum = minimum;
    run
}

fn file_click(app: &mut TuiApp, x: u16, y: u16) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse_event(mouse(kind, x, y));
    }
}

pub(super) fn subtasks_classification() -> PlanClassification {
    let mut score = xhigh_classification(9);
    let PlanClassification::Scored(a) = &mut score else {
        panic!()
    };
    a.breakdown = Some(crate::artifacts::Breakdown::parse(&json!({"subtasks":[
 {"id":"cli","title":"Add CLI","scope":"Use parser","verification":"Run CLI","complexity":"low","depends_on":[{"id":"parser","reason":"Needs parser"}]},
 {"id":"parser","title":"Parse","scope":"Read tokens","verification":"Check output","complexity":"medium","depends_on":[]}],"no_split_reason":null})));
    score
}
