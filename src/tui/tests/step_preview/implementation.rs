use super::*;

#[test]
fn implement_row_saved_add_delete_binary_and_size_limit() {
    let (_temp, root) = temp_git_root();
    let run =
        implementation_checkpoint_task(&root, &["tracked.txt", "added.txt", "binary.dat", "big"]);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    fs::write(root.join("added.txt"), "no final newline").unwrap();
    fs::write(root.join("binary.dat"), [0, 1, 2]).unwrap();
    fs::write(root.join("big"), "x".repeat(FILE_SIZE_LIMIT as usize + 1)).unwrap();
    crate::git::run_git_at(&root, ["add", "added.txt", "binary.dat", "big"]).unwrap();
    crate::git::run_git_at(&root, ["rm", "tracked.txt"]).unwrap();
    fs::write(&patch, crate::git::GitRepo::diff_binary(&root).unwrap()).unwrap();
    let load = |name: &str| {
        load_git_diff_target_content(
            &root,
            &GitDiffTarget::Saved(Box::new(SavedDiff {
                task: run.metadata.id,
                step: "implement".into(),
                sequence: execution.sequence,
                path: name.into(),
                live: None,
            })),
        )
    };
    let added = load("added.txt");
    let GitDiffContent::Diff(doc) = added else {
        panic!("{added:?}")
    };
    assert_side_text(&doc, DiffSideForTest::Right, &["no final newline"]);
    let GitDiffContent::Diff(doc) = load("tracked.txt") else {
        panic!("missing deletion")
    };
    assert_side_text(&doc, DiffSideForTest::Left, &["base"]);
    assert!(matches!(load("binary.dat"), GitDiffContent::Binary));
    assert!(matches!(load("big"), GitDiffContent::TooLarge(_)));
    assert!(matches!(load("../unsafe"), GitDiffContent::Unreadable(_)));
}

#[test]
fn implementation_preview_refactor_title_and_rework_baseline_without_render_io() {
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(
        &root,
        "refactor",
        "output.json",
        &json!({
            "summary": "Tightened implementation",
            "validation_summary": "checked",
            "changed_files": ["src/main.rs", "src/lib.rs"],
            "file_line_stats": [
                {"path": "src/main.rs", "deleted": 1, "added": 3, "modified": 2},
                {"path": "src/lib.rs", "deleted": 0, "added": 0, "modified": 0}
            ],
            "patch_artifact": null
        })
        .to_string(),
    );
    let mut refactor = run.metadata.step_executions[0].clone();
    refactor.sequence = 3;
    refactor.step_id = "refactor".into();
    refactor.role = Some(HarnessRole::Refactor);
    let mut implement = refactor.clone();
    implement.sequence = 1;
    implement.step_id = "implement".into();
    implement.role = Some(HarnessRole::WorkflowImplement);
    implement.execution_dir = "00-implement".into();
    let mut rework = refactor.clone();
    rework.sequence = 2;
    rework.step_id = "rework-1".into();
    rework.role = Some(HarnessRole::WorkflowImplement);
    rework.execution_dir = "02-rework-1".into();
    let mut later = refactor.clone();
    later.sequence = 4;
    later.step_id = "rework-2".into();
    later.role = Some(HarnessRole::WorkflowImplement);
    later.execution_dir = "04-rework-2".into();
    run.metadata.step_executions = vec![implement, rework, refactor.clone(), later];

    let dialog = CompletionResultDialog::for_step(&run, "refactor", Some(&refactor), None);
    assert_eq!(dialog.title, "Refactor");
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    app.show_step_preview(dialog);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 110, 32);
    assert!(text.contains("Refactor"), "{text}");
    assert!(
        text.contains("Changed files (2) · vs Rework #1  -1  +3  ~2"),
        "{text}"
    );
    assert!(text.contains("- src/main.rs"), "{text}");
    assert!(text.contains("- src/lib.rs"), "{text}");
    render_to_text(&mut app, 52, 30);
    let wide = render_to_text(&mut app, 110, 32);
    let click_text = |app: &mut TuiApp, label: &str, badge: &str| {
        let (y, line) = wide
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(label))
            .unwrap();
        let x = line[..line.find(badge).unwrap()].chars().count();
        file_click(app, x as u16, y as u16);
    };
    click_text(&mut app, "Changed files", "+3");
    assert!(git_diff_tabs(&app).is_empty());
    click_text(&mut app, "- src/main.rs", "+3");
    assert!(matches!(
        &git_diff_tabs(&app)[0].target,
        GitDiffTarget::Saved(target)
            if target.sequence == refactor.sequence && target.path == "src/main.rs"
    ));
    drop(_guard);
    finish_diff_loads(&mut app);
}

fn refactor_result_json() -> String {
    json!({
        "summary": "Tightened implementation",
        "validation_summary": "checked",
        "changed_files": ["src/main.rs", "src/lib.rs"],
        "file_line_stats": [
            {"path": "src/main.rs", "deleted": 1, "added": 3, "modified": 2},
            {"path": "src/lib.rs", "deleted": 0, "added": 0, "modified": 0}
        ],
        "patch_artifact": null
    })
    .to_string()
}

fn refactor_history_request(
    owner: u32,
    step: &str,
    model: &str,
    effort: &str,
) -> crate::artifacts::ModelRequest {
    let mut request = recorded_request();
    request.owner = owner;
    request.selection.step = step.into();
    request.selection.model = Some(model.into());
    request.selection.effort = Some(effort.into());
    let evidence = request.evidence.as_mut().unwrap();
    evidence.model_id = Some(model.into());
    evidence.model = Some(model.into());
    evidence.effort = Some(effort.into());
    request
}

fn refactor_preview_owner(task_id: uuid::Uuid) -> TaskCardDialogOwner {
    TaskCardDialogOwner {
        scope: TaskDetailHitScope::Dashboard,
        selection: TaskCardSelection::Recent(task_id),
    }
}

#[test]
fn refactor_preview_includes_only_refactor_history_before_result() {
    use crate::tui::task_cost::{AttemptUsage, TokenCount, UsageTokens};
    let (_temp, root) = temp_root();
    let (mut run, _) =
        single_artifact_recent_task(&root, "refactor", "output.json", &refactor_result_json());
    let base = run.metadata.step_executions[0].clone();
    let mut implement = base.clone();
    implement.sequence = 1;
    implement.step_id = "implement".into();
    implement.role = Some(HarnessRole::WorkflowImplement);
    implement.execution_dir = "01-implement".into();
    implement.requests = vec![refactor_history_request(
        1,
        "implement",
        "distinct-implement-model",
        "high",
    )];
    let mut rework = base.clone();
    rework.sequence = 2;
    rework.step_id = "rework-1".into();
    rework.role = Some(HarnessRole::WorkflowImplement);
    rework.execution_dir = "02-rework-1".into();
    rework.requests = vec![refactor_history_request(
        2,
        "rework-1",
        "distinct-rework-model",
        "high",
    )];
    let mut first_refactor = base.clone();
    first_refactor.sequence = 3;
    first_refactor.attempt = 1;
    first_refactor.execution_dir = "03-refactor".into();
    first_refactor.requests = vec![refactor_history_request(
        3,
        "refactor",
        "gpt-6.3-astra",
        "high",
    )];
    let mut latest_refactor = base.clone();
    latest_refactor.sequence = 4;
    latest_refactor.attempt = 2;
    latest_refactor.requests = vec![refactor_history_request(
        4,
        "refactor",
        "gpt-6.3-astra",
        "low",
    )];
    run.metadata.step_executions = vec![implement, rework, first_refactor, latest_refactor.clone()];
    let usage = BTreeMap::from([
        (
            3,
            AttemptUsage::from_cost(
                None,
                UsageTokens {
                    input: TokenCount::recorded(1_200_000),
                    output: TokenCount::recorded(25_120),
                    cached: TokenCount::recorded(60),
                },
            ),
        ),
        (
            4,
            AttemptUsage::from_cost(
                None,
                UsageTokens {
                    input: TokenCount::recorded(2_400_000),
                    output: TokenCount::recorded(50_240),
                    cached: TokenCount::recorded(120),
                },
            ),
        ),
    ]);
    let dialog = CompletionResultDialog::for_step_with_usage(
        &run,
        "refactor",
        Some(&latest_refactor),
        Some(refactor_preview_owner(run.metadata.id)),
        &usage,
    );
    let history = dialog.history.as_ref().expect("refactor preview history");
    assert_eq!(
        history
            .rows
            .iter()
            .map(|row| row.sequence)
            .collect::<Vec<_>>(),
        [3, 4]
    );
    assert_eq!(history.rows[0].settings[0].provider, "Codex");
    assert_eq!(history.rows[0].settings[0].model, "Astra 6.3");
    assert_eq!(history.rows[0].settings[0].effort, "High");
    assert_eq!(history.rows[0].settings[0].confirmed, "Yes");
    assert_eq!(history.rows[0].settings[0].tokens_in, "1.2M");
    assert_eq!(history.rows[0].settings[0].tokens_out, "25.1k");
    assert_eq!(history.rows[0].settings[0].cached, "60");
    assert_eq!(history.rows[1].settings[0].effort, "Low");
    assert_eq!(history.rows[1].settings[0].tokens_in, "2.4M");
    assert!(
        history.markdown.contains("| 1.2M | 25.1k | 60 |"),
        "{}",
        history.markdown
    );
    assert!(
        history.markdown.contains("| 2.4M | 50.2k | 120 |"),
        "{}",
        history.markdown
    );
    assert!(
        !history.markdown.contains("distinct-implement-model"),
        "{}",
        history.markdown
    );
    assert!(
        !history.markdown.contains("distinct-rework-model"),
        "{}",
        history.markdown
    );

    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.live_execution_usages.insert(task_id, usage);
    app.open_core_tab(MainView::Dashboard);
    app.show_step_preview(dialog);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let wide = render_to_text(&mut app, 170, 40);
    assert!(wide.contains("Astra 6.3"), "{wide}");
    assert!(wide.contains("1.2M"), "{wide}");
    assert!(wide.contains("2.4M"), "{wide}");
    assert!(!wide.contains("distinct-implement-model"), "{wide}");
    assert!(!wide.contains("distinct-rework-model"), "{wide}");
    let history_pos = wide.find("Astra 6.3").unwrap();
    let usage_pos = wide.find("1.2M").unwrap();
    let summary_pos = wide.find("Tightened implementation").unwrap();
    let files_pos = wide.find("Changed files").unwrap();
    assert!(
        history_pos < summary_pos && usage_pos < summary_pos && summary_pos < files_pos,
        "{wide}"
    );
    let narrow = render_to_text(&mut app, 52, 50);
    assert!(
        narrow.contains("Provider:") || narrow.contains("Confirmed:"),
        "{narrow}"
    );
    assert!(narrow.contains("Tightened implementation"), "{narrow}");
    assert!(narrow.contains("Changed files"), "{narrow}");
    drop(_guard);
}

#[test]
fn refactor_preview_history_missing_evidence_and_no_executions() {
    let (_temp, root) = temp_root();
    let (run, _) =
        single_artifact_recent_task(&root, "refactor", "output.json", &refactor_result_json());
    let execution = run.metadata.step_executions[0].clone();
    assert!(execution.requests.is_empty());
    let dialog = CompletionResultDialog::for_step_with_usage(
        &run,
        "refactor",
        Some(&execution),
        Some(refactor_preview_owner(run.metadata.id)),
        &BTreeMap::new(),
    );
    let history = dialog.history.as_ref().expect("placeholder history row");
    assert_eq!(history.rows.len(), 1);
    let cells = &history.rows[0].settings[0];
    assert_eq!(cells.provider, "—");
    assert_eq!(cells.model, "—");
    assert_eq!(cells.effort, "—");
    assert_eq!(cells.confirmed, "—");
    assert_eq!(cells.tokens_in, "—");
    assert_eq!(cells.tokens_out, "—");
    assert_eq!(cells.cached, "—");

    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_core_tab(MainView::Dashboard);
    app.show_step_preview(dialog);
    let _guard = crate::tui::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 120, 32);
    assert!(text.contains("Tightened implementation"), "{text}");
    assert!(text.contains("—"), "{text}");
    drop(_guard);

    let (_temp2, root2) = temp_root();
    let (implement_only, _) =
        single_artifact_recent_task(&root2, "implement", "output.json", &refactor_result_json());
    let dialog = CompletionResultDialog::for_step_with_usage(
        &implement_only,
        "refactor",
        None,
        Some(refactor_preview_owner(implement_only.metadata.id)),
        &BTreeMap::new(),
    );
    assert!(dialog.history.is_none());
}

#[test]
fn step_preview_history_gate_keeps_implement_review_and_excludes_unrelated() {
    let (_temp, root) = temp_root();
    let (mut run, _) =
        single_artifact_recent_task(&root, "refactor", "output.json", &refactor_result_json());
    let base = run.metadata.step_executions[0].clone();
    let with_request = |step_id: &str, sequence: u32, model: &str| {
        let mut execution = base.clone();
        execution.sequence = sequence;
        execution.step_id = step_id.into();
        execution.execution_dir = format!("{sequence:02}-{step_id}");
        execution.requests = vec![refactor_history_request(sequence, step_id, model, "high")];
        execution
    };
    let implement = with_request("implement", 2, "gate-implement-model");
    let review = with_request("review", 3, "gate-review-model");
    let plan = with_request("plan", 4, "gate-plan-model");
    let mut cleanup = with_request("cleanup", 5, "gate-cleanup-model");
    cleanup.role = Some(HarnessRole::Refactor);
    run.metadata.step_executions = vec![base, implement.clone(), review.clone(), plan, cleanup];
    let owner = refactor_preview_owner(run.metadata.id);
    let execution_for = |step_id: &str| {
        run.metadata
            .step_executions
            .iter()
            .find(|execution| execution.step_id == step_id)
            .cloned()
    };
    let has_history = |step_id: &str, origin| {
        CompletionResultDialog::for_step_with_usage(
            &run,
            step_id,
            execution_for(step_id).as_ref(),
            origin,
            &BTreeMap::new(),
        )
        .history
        .is_some()
    };
    assert!(has_history("implement", Some(owner)));
    assert!(has_history("review", Some(owner)));
    assert!(has_history("refactor", Some(owner)));
    assert!(!has_history("refactor", None));
    assert!(!has_history("plan", Some(owner)));
    assert!(!has_history("cleanup", Some(owner)));

    let refactor_dialog = CompletionResultDialog::for_step_with_usage(
        &run,
        "refactor",
        execution_for("refactor").as_ref(),
        Some(owner),
        &BTreeMap::new(),
    );
    let history = refactor_dialog.history.as_ref().unwrap();
    assert!(
        !history.markdown.contains("gate-cleanup-model"),
        "{}",
        history.markdown
    );
    assert!(
        !history.markdown.contains("gate-implement-model"),
        "{}",
        history.markdown
    );
}
