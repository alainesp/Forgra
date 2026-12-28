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
