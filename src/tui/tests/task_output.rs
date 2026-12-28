use super::*;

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
