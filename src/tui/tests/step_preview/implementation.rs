use super::*;

#[test]
fn implement_row_approval_reuses_snapshot_and_rejects_stale_return() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt", "other"]);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    fs::write(worktree.join("tracked.txt"), "first\n").unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let origin = app.active_tab_id().unwrap();
    for i in 0..2 {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 36);
        let y = text
            .lines()
            .position(|s| s.contains("- tracked.txt"))
            .unwrap() as u16;
        let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 3;
        if i == 0 {
            app.handle_mouse_event(mouse(MouseEventKind::Down(MouseButton::Left), x, y));
            app.handle_mouse_event(mouse(MouseEventKind::Drag(MouseButton::Left), x + 4, y));
            app.handle_mouse_event(mouse(MouseEventKind::Up(MouseButton::Left), x + 4, y));
            assert!(git_diff_tabs(&app).is_empty());
        }
        file_click(&mut app, x, y);
        drop(_guard);
        finish_diff_loads(&mut app);
        assert_eq!(git_diff_tabs(&app).len(), 1);
        let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
            panic!("{:?}", git_diff_tabs(&app)[0].content)
        };
        assert_side_text(doc, DiffSideForTest::Right, &["first"]);
        if i == 0 {
            app.activate_tab_by_id(origin);
            fs::write(worktree.join("tracked.txt"), "second\n").unwrap();
            let snapshot = git_diff_tabs(&app)[0].target.clone();
            app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
                .unwrap();
            finish_diff_loads(&mut app);
            assert_eq!(git_diff_tabs(&app).len(), 2);
            assert!(
                matches!(active_tab_kind(&app), Some(MainTabKind::GitDiff(d)) if d.target == snapshot)
            );
            let other = app
                .tabs
                .iter()
                .find(|t| matches!(&t.kind, MainTabKind::GitDiff(d) if d.target != snapshot))
                .unwrap()
                .id;
            app.close_tab_by_id(other);
            app.activate_tab_by_id(origin);
            assert!(app.pending_user_question_dialog().is_none());
            let key = app.dismissed_user_questions.iter().next().unwrap().clone();
            app.restore_dismissed_user_question(&key);
        }
    }
    app.close_active_tab();
    assert!(app.pending_user_question_dialog().is_some());
    let text = render_to_text(&mut app, 120, 36);
    let y = text
        .lines()
        .position(|s| s.contains("- tracked.txt"))
        .unwrap() as u16;
    let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 2;
    file_click(&mut app, x, y);
    app.recent_tasks[0]
        .metadata
        .step_mut("implement")
        .unwrap()
        .pending_question = None;
    app.close_active_tab();
    assert!(app.pending_user_question_dialog().is_none());
}

#[test]
fn numbered_rework_checkpoint_diff_pins_saved_patch_without_render_io() {
    check_saved_checkpoint_diff("rework-2");
}

#[test]
fn refactor_checkpoint_diff_pins_saved_patch_without_render_io() {
    check_saved_checkpoint_diff("refactor");
}

fn check_saved_checkpoint_diff(step: &str) {
    let (_temp, root) = temp_git_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        step,
        "Approve?",
        UserQuestionPresentation::Checkpoint { step: step.into() },
        OffsetDateTime::now_utc(),
    );
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    write_json(
        step_artifact_path(&run, step),
        &json!({
            "summary": "Repaired",
            "validation_summary": "checked",
            "changed_files": ["tracked.txt"],
            "file_line_stats": null,
            "patch_artifact": null
        }),
    )
    .unwrap();
    let worktree = crate::git::GitRepo::require(&root)
        .unwrap()
        .create_worktree(run.metadata.id, step)
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    let repair = metadata.step_mut(step).unwrap();
    repair.worktree = Some(worktree.clone());
    repair.retry_state.rework = (step != "refactor").then_some(crate::artifacts::ReworkOrigin {
        trigger: crate::artifacts::ReworkTrigger::Review,
        execution: 1,
    });
    store.replace_metadata(&metadata).unwrap();
    fs::write(worktree.join("tracked.txt"), "saved-repair\n").unwrap();
    let patch = crate::git::GitRepo::diff_binary(&worktree).unwrap();
    store.write_patch_artifacts(step, &patch).unwrap();
    fs::write(worktree.join("tracked.txt"), "later-edit\n").unwrap();
    let question_path = pending_question_path(&run, step);
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    question["output_schema"] = json!({"title": "ImplementationResult", "type": "object"});
    write_json(&question_path, &question).unwrap();
    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let text = render_to_text(&mut app, 120, 36);
        let row = text
            .lines()
            .position(|s| s.contains("- tracked.txt"))
            .unwrap() as u16;
        let column = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 3;
        file_click(&mut app, column, row);
    }
    finish_diff_loads(&mut app);
    assert!(matches!(&git_diff_tabs(&app)[0].target, GitDiffTarget::Saved(t) if t.live.is_none()));
    app.close_active_tab();
    assert_eq!(
        app.open_implementation_checkpoint_diff_tabs(run.metadata.id, step)
            .unwrap(),
        1
    );
    finish_diff_loads(&mut app);
    let _guard = crate::tui::guarded_fs::forbid_io();
    for _ in 0..2 {
        let text = render_to_text(&mut app, 130, 36);
        if step != "refactor" {
            assert!(text.contains("Rework #2 · cumulative snapshot"), "{text}");
        }
        assert!(text.contains("saved-repair"), "{text}");
        assert!(!text.contains("later-edit"));
    }
}

#[test]
fn implement_row_saved_patch_pins_execution_and_handles_missing_blob() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let store = ArtifactStore::find_from(&root, run.metadata.id).unwrap();
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    let target = GitDiffTarget::Saved(Box::new(SavedDiff {
        task: run.metadata.id,
        step: "implement".into(),
        sequence: execution.sequence,
        path: "tracked.txt".into(),
        live: None,
    }));
    let load = || load_git_diff_target_content(&root, &target);
    assert!(matches!(load(), GitDiffContent::Unreadable(_)));
    fs::write(root.join("tracked.txt"), "saved\n").unwrap();
    let original = crate::git::GitRepo::diff_binary(&root).unwrap();
    fs::write(&patch, &original).unwrap();
    fs::write(root.join("tracked.txt"), "later\n").unwrap();
    run.metadata.step_mut("implement").unwrap().attempts += 1;
    run.metadata
        .record_step_execution_start("implement", 2, OffsetDateTime::now_utc());
    store.replace_metadata(&run.metadata).unwrap();
    let content = load();
    let GitDiffContent::Diff(doc) = content else {
        panic!("{content:?}")
    };
    assert_side_text(&doc, DiffSideForTest::Left, &["base"]);
    assert_side_text(&doc, DiffSideForTest::Right, &["saved"]);
    assert!(doc.right_title.contains("Saved snapshot"));
    fs::write(&patch, original.replace("+saved", "+wrong")).unwrap();
    assert!(matches!(load(), GitDiffContent::Unreadable(_)));
    fs::write(&patch,"diff --git a/tracked.txt b/tracked.txt\nindex 12345678..87654321 100644\n--- a/tracked.txt\n+++ b/tracked.txt\n@@ -7 +7 @@\n-a\n+b\n@@ -15 +15 @@\n-c\n+d\n").unwrap();
    let GitDiffContent::Diff(doc) = load() else {
        panic!("missing sections")
    };
    assert!(doc.right_title.contains("Saved sections only"));
    assert_eq!(doc.rows.last().unwrap().right.as_ref().unwrap().number, 15);
    let mut app = test_app(root.clone());
    let mut tab = GitDiffTab::new(target.clone(), GitDiffContent::Diff(doc.clone()));
    tab.layout_mode = GitDiffLayoutMode::Unified;
    app.push_tab(MainTabKind::GitDiff(tab));
    let text = render_to_text(&mut app, 110, 36);
    let gap = text
        .lines()
        .find(|s| s.contains("omitted lines"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(!gap.contains('0'), "{gap}");
    assert!(
        doc.rows
            .iter()
            .any(|r| r.left.as_ref().is_some_and(|l| l.text.contains("omitted")))
    );
}

#[test]
fn implement_row_grouped_child_and_background_close() {
    let (_temp, root) = temp_root();
    let done = TaskStatus::Completed;
    let (parent, first, mut second) = dashboard_subtask_group_tasks(&root, done, done, done);
    let card = TaskCardSelection::Recent(parent.metadata.id);
    let child = second.metadata.id;
    second.metadata.steps[0].id = "implement".into();
    record_test_step_executions(&mut second.metadata);
    let dir = second
        .task_dir
        .join(&second.metadata.step_executions[0].execution_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("output.json"),
        json!({"summary":"child","validation_summary":"ok","changed_files":["child.rs"]})
            .to_string(),
    )
    .unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![parent, first, second];
    app.open_core_tab(MainView::Dashboard);
    for background in [false, true] {
        click_step(&mut app, TaskDetailHitScope::Dashboard, card);
        let text = render_to_text(&mut app, 140, 36);
        let y = text
            .lines()
            .position(|s| s.contains("- child.rs"))
            .unwrap_or_else(|| panic!("{text}")) as u16;
        let x = app
            .layout
            .completion_result_body_hit
            .as_ref()
            .unwrap()
            .text_area
            .x
            + 2;
        file_click(&mut app, x, y);
        assert!(matches!(&git_diff_tabs(&app)[0].target,GitDiffTarget::Saved(t) if t.task==child));
        let id = app.active_tab_id().unwrap();
        if background {
            app.open_core_tab(MainView::Charts);
        }
        app.close_tab_by_id(id);
        if background {
            assert!(matches!(
                active_tab_kind(&app),
                Some(MainTabKind::Core(MainView::Charts))
            ));
            assert!(app.pending_completion_result_dialog().is_none());
        } else {
            assert_eq!(app.selected_task_card, Some(card));
            assert_eq!(
                app.pending_completion_result_dialog().unwrap().task_id,
                child
            );
            app.handle_completion_result_dialog_key(KeyEvent::new(
                KeyCode::Esc,
                KeyModifiers::NONE,
            ));
        }
    }
}

#[test]
fn implement_row_released_worktree_uses_saved_rename_for_both_names() {
    let (_temp, root) = temp_git_root();
    let run = implementation_checkpoint_task(&root, &["tracked.txt", "renamed.txt"]);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    crate::git::run_git_at(&root, ["mv", "tracked.txt", "renamed.txt"]).unwrap();
    fs::write(&patch, crate::git::GitRepo::diff_binary(&root).unwrap()).unwrap();
    let mut app = test_app(root);
    let origin = app.active_tab_id().unwrap();
    let mut first = None;
    for name in ["tracked.txt", "renamed.txt", "tracked.txt", "renamed.txt"] {
        let text = render_to_text(&mut app, 120, 36);
        let y = text
            .lines()
            .position(|s| s.contains(&format!("- {name}")))
            .unwrap() as u16;
        let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 3;
        file_click(&mut app, x, y);
        if name == "renamed.txt" {
            finish_diff_loads(&mut app);
            let text = render_to_text(&mut app, 120, 36);
            assert!(text.contains("Saved snapshot"), "{text}");
        }
        assert_eq!(git_diff_tabs(&app).len(), 1);
        let id = app.active_tab_id().unwrap();
        assert_eq!(*first.get_or_insert(id), id);
        app.activate_tab_by_id(origin);
        let key = app.dismissed_user_questions.iter().next().unwrap().clone();
        app.restore_dismissed_user_question(&key);
    }
}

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
fn implement_row_stopped_checkpoint_opens_saved_binary_and_rejects_truncation() {
    use crate::workflows::types::{ImplementationResult, PermissionPosture, Step};
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["binary.dat"]);
    let id = run.metadata.id;
    let store = ArtifactStore::find_from(&root, id).unwrap();
    let step = Step::harness::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        Vec::new(),
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap();
    run.metadata
        .set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    run.metadata.status = TaskStatus::Blocked;
    let step = run.metadata.step_mut("implement").unwrap();
    step.status = StepStatus::Blocked;
    step.pending_question = None;
    step.error = Some("checkpoint blocked the workflow".into());
    store.replace_metadata(&run.metadata).unwrap();
    store.remove_question("implement").unwrap();
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let path = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    fs::write(root.join("binary.dat"), [0, 1, 2]).unwrap();
    let patch = crate::git::GitRepo::diff_binary(&root).unwrap();
    fs::write(&path, &patch).unwrap();
    let (mut app, tx, _) = test_app_with_channels(root.clone());
    app.selected_task_card = Some(TaskCardSelection::Recent(id));
    app.resume_selected_dashboard_task(&tx);
    let text = render_to_text(&mut app, 120, 36);
    let y = text
        .lines()
        .position(|s| s.contains("- binary.dat"))
        .unwrap_or_else(|| panic!("{text}")) as u16;
    let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 2;
    file_click(&mut app, x, y);
    finish_diff_loads(&mut app);
    let text = render_to_text(&mut app, 120, 36);
    assert!(
        text.contains("Saved snapshot") && text.contains("Binary file"),
        "{text}"
    );
    let target = git_diff_tabs(&app)[0].target.clone();
    app.close_active_tab();
    assert!(
        app.pending_user_question_dialog()
            .unwrap()
            .question_path
            .is_none()
    );
    for end in ["GIT binary patch\n", "\n\n"] {
        let (prefix, _) = patch.split_once(end).unwrap();
        fs::write(&path, format!("{prefix}{end}")).unwrap();
        assert!(matches!(
            load_git_diff_target_content(&root, &target),
            GitDiffContent::Unreadable(_)
        ));
    }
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

#[test]
fn implementation_approval_refactor_title_and_fallback_comparison() {
    let (_temp, root) = temp_root();
    let run = waiting_question_task_with_id(
        &root,
        None,
        "plan_implement_review",
        "refactor",
        "Refactor completed. Continue?",
        UserQuestionPresentation::Checkpoint {
            step: "refactor".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        step_artifact_path(&run, "refactor"),
        &json!({
            "summary": "Refactored",
            "validation_summary": "checked",
            "changed_files": ["src/lib.rs"],
            "file_line_stats": null,
            "patch_artifact": null
        }),
    )
    .unwrap();
    let question_path = pending_question_path(&run, "refactor");
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    question["output_schema"] = json!({"title": "ImplementationResult", "type": "object"});
    write_json(&question_path, &question).unwrap();

    let mut app = test_app(root);
    app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
    let _guard = crate::tui::guarded_fs::forbid_io();
    let text = render_to_text(&mut app, 110, 32);
    assert!(text.contains("Refactor Results"), "{text}");
    assert!(!text.contains("Implementation Result"), "{text}");
    assert!(
        text.contains("Changed files (1) · vs accepted implementation"),
        "{text}"
    );
    assert!(text.contains("stats unavailable"), "{text}");
    assert!(text.contains("- src/lib.rs"), "{text}");
}

#[test]
fn implement_row_live_modes_and_binary_rename_aliases() {
    let (_temp, root) = temp_git_root();
    fs::write(root.join("old.bin"), [0, 1, 2]).unwrap();
    commit_all(&root, "add binary");
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt", "old.bin", "new.bin"]);
    let (_store, worktree) = attach_implementation_worktree(&root, &mut run);
    crate::git::run_git_at(&worktree, ["config", "core.filemode", "false"]).unwrap();
    crate::git::run_git_at(&worktree, ["update-index", "--chmod=+x", "tracked.txt"]).unwrap();
    crate::git::run_git_at(&worktree, ["mv", "old.bin", "new.bin"]).unwrap();
    let mut app = test_app(root);
    app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
        .unwrap();
    finish_diff_loads(&mut app);
    let tabs = git_diff_tabs(&app);
    assert_eq!(tabs.len(), 2);
    let GitDiffContent::Diff(doc) = &tabs[0].content else {
        panic!("{tabs:?}")
    };
    assert!(!doc.clean);
    assert!(doc.newline_note.contains("100644 → 100755"));
    assert!(matches!(tabs[1].content, GitDiffContent::Binary));
    app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
        .unwrap();
    assert_eq!(git_diff_tabs(&app).len(), 2);
}

#[test]
fn implement_row_git_prefixes_and_mixed_quoted_renames() {
    let (_temp, root) = temp_git_root();
    let old = "old name.txt";
    let new = "日本語.txt";
    fs::write(root.join(old), "original\n").unwrap();
    commit_all(&root, "add old name");
    let run = implementation_checkpoint_task(&root, &[old, new, "tracked.txt"]);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let patch = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    crate::git::run_git_at(&root, ["mv", old, new]).unwrap();
    fs::write(root.join("tracked.txt"), "edited\n").unwrap();
    for config in [
        "diff.noprefix=false",
        "diff.mnemonicPrefix=true",
        "diff.noprefix=true",
    ] {
        let text = crate::git::run_git_at(
            &root,
            [
                "-c",
                config,
                "-c",
                "core.quotePath=true",
                "diff",
                "--binary",
                "HEAD",
                "--",
            ],
        )
        .unwrap();
        fs::write(&patch, &text).unwrap();
        for path in [old, new, "tracked.txt"] {
            let target = GitDiffTarget::Saved(Box::new(SavedDiff {
                task: run.metadata.id,
                step: "implement".into(),
                sequence: execution.sequence,
                path: path.into(),
                live: None,
            }));
            let content = load_git_diff_target_content(&root, &target);
            let GitDiffContent::Diff(doc) = content else {
                panic!("{config} {content:?} {text}")
            };
            if path == "tracked.txt" {
                assert_side_text(&doc, DiffSideForTest::Right, &["edited"]);
            } else {
                assert_eq!(doc.left_title, old);
                assert_eq!(doc.right_title, new);
            }
        }
    }
}

#[test]
fn implement_row_reuses_expired_bulk_tab_with_saved_fallback() {
    let (_temp, root) = temp_git_root();
    let mut run = implementation_checkpoint_task(&root, &["tracked.txt"]);
    let (store, _) = attach_implementation_worktree(&root, &mut run);
    let execution = run.metadata.latest_step_execution("implement").unwrap();
    let path = run
        .task_dir
        .join(&execution.execution_dir)
        .join("patch.patch");
    fs::write(root.join("tracked.txt"), "saved\n").unwrap();
    fs::write(path, crate::git::GitRepo::diff_binary(&root).unwrap()).unwrap();
    let mut app = test_app(root);
    let origin = app.active_tab_id().unwrap();
    app.open_implementation_checkpoint_diff_tabs(run.metadata.id, "implement")
        .unwrap();
    let bulk = app.active_tab_id().unwrap();
    run.metadata.step_mut("implement").unwrap().worktree = None;
    store.replace_metadata(&run.metadata).unwrap();
    finish_diff_loads(&mut app);
    assert!(matches!(
        git_diff_tabs(&app)[0].content,
        GitDiffContent::Unreadable(_)
    ));
    app.activate_tab_by_id(origin);
    let text = render_to_text(&mut app, 120, 36);
    let y = text
        .lines()
        .position(|s| s.contains("- tracked.txt"))
        .unwrap_or_else(|| panic!("{text}")) as u16;
    let x = app.layout.approval_body_hit.as_ref().unwrap().text_area.x + 2;
    file_click(&mut app, x, y);
    finish_diff_loads(&mut app);
    assert_eq!(app.active_tab_id(), Some(bulk));
    assert_eq!(git_diff_tabs(&app).len(), 1);
    let GitDiffContent::Diff(doc) = &git_diff_tabs(&app)[0].content else {
        panic!("missing fallback")
    };
    assert!(doc.right_title.contains("Saved snapshot"));
    assert_side_text(doc, DiffSideForTest::Right, &["saved"]);
}
