use super::*;

#[test]
fn interactive_session_card_clean_removes_record_and_artifacts() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let transcript = interactive_transcript_dir(&root).join("clean.log");
    let attachment_dir = interactive_transcript_dir(&root)
        .join("attachments")
        .join("clean-session");
    let attachment_path = attachment_dir.join("image.png");
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::create_dir_all(&attachment_dir).unwrap();
    fs::write(&transcript, "clean transcript").unwrap();
    fs::write(&attachment_path, [1_u8, 2, 3]).unwrap();
    let attachment = HarnessImageAttachment {
        name: "image".to_owned(),
        path: attachment_path.clone(),
        mime_type: "image/png".to_owned(),
        width: 1,
        height: 1,
        size_bytes: 3,
    };
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Antigravity,
        "Clean Antigravity session".to_owned(),
        root.clone(),
        Some(transcript.clone()),
        Vec::new(),
        vec![attachment],
        0,
    );
    record.live_tab_id = None;
    record.mark_terminal(InteractiveSessionStatus::Completed);
    let session_id = record.id;
    app.add_interactive_session(record).unwrap();
    app.selected_task_card = Some(TaskCardSelection::Session(session_id));

    app.cleanup_interactive_session_card(session_id);

    assert!(
        app.interactive_sessions
            .iter()
            .all(|record| record.id != session_id)
    );
    assert_eq!(app.selected_task_card, None);
    assert!(!transcript.exists());
    assert!(!attachment_path.exists());
    assert!(!interactive_session_metadata_path(&root, session_id).exists());
}

#[test]
fn checkout_gate_idle_stop_requires_confirmation_in_saved_task_output() {
    let (_temp, root) = temp_git_root();
    let (mut app, tx, logs) = test_app_with_channels(root.clone());
    let task = queued_recent_task(&root, "idle blocker", OffsetDateTime::UNIX_EPOCH);
    let id = task.metadata.id;
    crate::checkout_gate::register(&root, &task.metadata).unwrap();
    app.recent_tasks = vec![task];
    app.open_task_tab(id);
    let tab = app.active_pane_tab_id().unwrap();
    app.handle_task_output_key(tab, KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
    let (_, action) = app.confirmation.take().expect("stop confirmation");
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&id)
    );
    app.execute_confirmed(action, &tx, &logs).unwrap();
    assert!(
        !crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&id)
    );
    assert_eq!(
        ArtifactStore::open(&root, id)
            .unwrap()
            .read_metadata()
            .unwrap()
            .status,
        TaskStatus::Stopped
    );
}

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
fn task_output_and_cost_views_price_saved_gpt_63_astra_usage() {
    let (_temp, root) = temp_root();
    let model = "gpt-6.3-astra";
    let request = crate::artifacts::RequestUsageRecord {
        model: Some(model.into()),
        service_tier: Some("standard".into()),
        input_tokens: 100_000,
        cached_input_tokens: 0,
        cache_write_input_tokens: Some(0),
        output_tokens: 0,
        ..Default::default()
    };
    let mut step = dashboard_priced_step("plan", Some(HarnessKind::Codex), model, request.usage());
    step.request_usage = vec![request];
    let mut metadata = TaskMetadata::new("astra", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![step];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store.write_prompt("plan", "saved prompt").unwrap();

    let mut app = test_app(root);
    app.refresh_tasks();
    let projected = &app.dashboard_task_projections[&metadata.id].cost;
    assert_eq!(projected.known_usd, 0.80);
    app.refresh_chart_cache();
    let totals = &app.charts.cached_aggregation().unwrap().totals;
    assert_eq!(totals.known_cost_usd, 0.80);
    let run = app.recent_task(metadata.id).unwrap();
    let history = forecast_history_samples(run);
    let mut candidate = run.metadata.clone();
    candidate.steps[0].status = StepStatus::Pending;
    let bands = estimate_candidate_task_cost_bands(&history, &candidate, OffsetDateTime::now_utc());
    assert_eq!(bands[0].band.mean_usd, 0.80);
    let frame = render_first_step_folder(&mut app, metadata.id);
    assert!(frame.contains("Attempt cost: $0.80"), "{frame}");
}

#[test]
fn invalid_commit_message_checkpoint_falls_back_to_generic_raw_artifact() {
    for (name, content, expect_raw) in [
        (
            "contract",
            Some(r#"{"subject":"Bad subject.","body":null}"#.to_owned()),
            true,
        ),
        (
            "deserialization",
            Some(r#"{"subject":"Valid","body":42,"extra":true}"#.to_owned()),
            true,
        ),
        ("malformed", Some("{ malformed".to_owned()), false),
        ("unreadable", None, false),
    ] {
        let (_temp, root) = temp_root();
        let run = waiting_question_task_with_id(
            &root,
            None,
            "checkpoint",
            "git",
            "Step completed. Continue, retry, or stop the workflow.",
            UserQuestionPresentation::Checkpoint {
                step: "git".to_owned(),
            },
            OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
        );
        let artifact_path = step_artifact_path(&run, "git");
        write_json(
            &artifact_path,
            &json!({"subject": "Fix issue", "body": null}),
        )
        .unwrap();
        let question_path = pending_question_path(&run, "git");
        let mut question: serde_json::Value = read_json(&question_path).unwrap();
        question["output_schema"] = json!({
            "title": "CommitMessage",
            "type": "object"
        });
        write_json(&question_path, &question).unwrap();

        let mut app = test_app(root);
        app.selected_task_card = Some(TaskCardSelection::Recent(run.metadata.id));
        if let Some(content) = content {
            fs::write(&artifact_path, content).unwrap();
        } else {
            fs::remove_file(&artifact_path).unwrap();
        }
        project_fixture_tasks(&mut app);
        let text = render_to_text(&mut app, 100, 30);
        assert!(text.contains("Workflow Checkpoint"), "{name}: {text}");
        assert!(!text.contains("Git Commit Message"), "{name}: {text}");
        if expect_raw {
            assert!(text.contains('{'), "{name}: {text}");
            assert!(text.contains("\"subject\""), "{name}: {text}");
        } else {
            assert!(
                text.contains("Checkpoint artifact could not be loaded."),
                "{name}: {text}"
            );
        }
    }
}

#[tokio::test]
async fn disabled_auto_open_output_resume_reuses_active_task_tab() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Stopped;
    let task_id = metadata.id;
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let (mut app, app_tx, _) = test_app_with_channels(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let output_tab_id = app.active_pane_tab_id().unwrap();
    app.selected_task_card = Some(TaskCardSelection::Recent(task_id));

    app.resume_selected_dashboard_task(&app_tx);

    assert!(app.confirmation.is_none());
    assert_eq!(app.active_pane_tab_id(), Some(output_tab_id));
    let MainTabKind::ActiveTask(tab) = active_tab_kind(&app).unwrap() else {
        panic!("expected active task tab");
    };
    let task_key = tab.task_key.unwrap();
    assert_eq!(tab.task_id, Some(task_id));
    let active = app.active_tasks.get(&task_key).unwrap();
    assert_eq!(active.tab_id, Some(output_tab_id));
    assert!(!active.detached);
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
fn task_output_browser_uses_execution_order_folders_for_new_tasks() {
    let (_temp, root) = temp_root();
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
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
            started_at: Some(now),
            completed_at: Some(now),
        },
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 2,
            worktree: None,
            artifact: Some("04-implement/output.json".to_owned()),
            patch: Some("04-implement/patch.patch".to_owned()),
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
            started_at: Some(now),
            completed_at: Some(now),
        },
        StepTaskMetadata {
            id: "tests".to_owned(),
            harness: None,
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("03-tests/output.json".to_owned()),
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
            started_at: Some(now),
            completed_at: Some(now),
        },
    ];
    metadata.step_executions = vec![
        StepExecutionRecord {
            retry_cause: None,
            interactive_import: false,
            outcome: None,
            forecast: Vec::new(),
            requests: Vec::new(),
            transcripts: Default::default(),
            transcript_routes: Default::default(),
            review_effort: None,
            invocation: None,
            difficulty: None,
            sequence: 1,
            execution_dir: "01-plan".to_owned(),
            step_id: "plan".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            retry_cause: None,
            interactive_import: false,
            outcome: None,
            forecast: Vec::new(),
            requests: Vec::new(),
            transcripts: Default::default(),
            transcript_routes: Default::default(),
            review_effort: None,
            invocation: None,
            difficulty: None,
            sequence: 2,
            execution_dir: "02-implement".to_owned(),
            step_id: "implement".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            retry_cause: None,
            interactive_import: false,
            outcome: None,
            forecast: Vec::new(),
            requests: Vec::new(),
            transcripts: Default::default(),
            transcript_routes: Default::default(),
            review_effort: None,
            invocation: None,
            difficulty: None,
            sequence: 3,
            execution_dir: "03-tests".to_owned(),
            step_id: "tests".to_owned(),
            attempt: 1,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
        StepExecutionRecord {
            retry_cause: None,
            interactive_import: false,
            outcome: None,
            forecast: Vec::new(),
            requests: Vec::new(),
            transcripts: Default::default(),
            transcript_routes: Default::default(),
            review_effort: None,
            invocation: None,
            difficulty: None,
            sequence: 4,
            execution_dir: "04-implement".to_owned(),
            step_id: "implement".to_owned(),
            attempt: 2,
            role: None,
            display_label: None,
            artifact_paths: Vec::new(),
            started_at: now,
            completed_at: Some(now),
        },
    ];
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    for execution_dir in ["01-plan", "02-implement", "03-tests", "04-implement"] {
        fs::create_dir_all(store.root().join(execution_dir)).unwrap();
    }
    fs::write(store.root().join("01-plan/plan.md"), "# Plan\n").unwrap();
    fs::write(
        store.root().join("02-implement/prompt.md"),
        "archived prompt",
    )
    .unwrap();
    fs::write(
        store.root().join("02-implement/output.json"),
        "{\"summary\":\"old\"}\n",
    )
    .unwrap();
    fs::write(
        store.root().join("02-implement/patch.patch"),
        "diff --git a/old b/old\n",
    )
    .unwrap();
    fs::write(
        store.root().join("02-implement/transcript.md"),
        "old transcript\n",
    )
    .unwrap();
    fs::write(
        store.root().join("03-tests/output.json"),
        "{\"passed\":true}\n",
    )
    .unwrap();
    fs::write(
        store.root().join("04-implement/prompt.md"),
        "current prompt",
    )
    .unwrap();
    fs::write(
        store.root().join("04-implement/output.json"),
        "{\"summary\":\"current\"}\n",
    )
    .unwrap();
    fs::write(
        store.root().join("04-implement/patch.patch"),
        "diff --git a/new b/new\n",
    )
    .unwrap();
    fs::write(
        store.root().join("04-implement/transcript.md"),
        "current transcript\n",
    )
    .unwrap();
    fs::write(
        store.root().join("04-implement/harness-invocations.json"),
        "[]\n",
    )
    .unwrap();

    let task_id = metadata.id;
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    let state = app.task_output_state_for_tab(tab_id).unwrap();

    assert_eq!(
        task_output_folder_labels(&state.entries),
        vec![
            "Execution history",
            "01-plan",
            "02-implement",
            "03-tests",
            "04-implement",
        ]
    );
    assert_eq!(state.expanded_steps, BTreeSet::from(["exec:4".to_owned()]));
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { path, .. }) if path == "04-implement/output.json"
    ));
    let visible_labels = task_output_entry_labels(&state.entries);
    assert!(visible_labels.iter().any(|label| label == "prompt.md"));
    assert!(visible_labels.iter().any(|label| label == "output.json"));
    assert!(visible_labels.iter().any(|label| label == "transcript.md"));
    assert!(visible_labels.iter().any(|label| label == "patch.patch"));
    assert!(
        !visible_labels
            .iter()
            .any(|label| label.contains("attempt-"))
    );
    assert!(
        !task_output_file_labels_and_paths(&state.entries)
            .iter()
            .any(|(_, path)| path.ends_with("harness-invocations.json"))
    );

    let retry_entries = task_output_entries(&run, &BTreeSet::from(["exec:2".to_owned()]));
    let retry_files = task_output_file_labels_and_paths(&retry_entries);
    assert!(retry_files.contains(&("prompt.md".to_owned(), "02-implement/prompt.md".to_owned(),)));
    assert!(retry_files.contains(&(
        "output.json".to_owned(),
        "02-implement/output.json".to_owned(),
    )));
    assert!(retry_files.contains(&(
        "patch.patch".to_owned(),
        "02-implement/patch.patch".to_owned(),
    )));
    assert!(retry_files.contains(&(
        "transcript.md".to_owned(),
        "02-implement/transcript.md".to_owned(),
    )));
    assert!(
        !retry_files
            .iter()
            .any(|(label, _)| label.contains("attempt-"))
    );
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
fn live_test_output_strips_color_and_normalizes_progress_lines() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_task_event(
        task_key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "tests".to_owned(),
                event: TranscriptEvent::tool_output(
                    Some("forgra/test-command".to_owned()),
                    Some("command".to_owned()),
                    "\x1b[32mgreen\x1b[0m\rprogress",
                ),
            },
        ),
    );
    let events = app.active_tasks[&task_key].semantic_transcript.events();
    assert_eq!(events.last().unwrap().body(), "green\nprogress");
}

#[test]
fn chat_fold_long_wrapped_command_output_positions_header_at_top() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut body = String::from("start-marker ");
    for _ in 0..40 {
        body.push_str("wrapword ");
    }
    body.push('\n');
    for index in 0..12 {
        body.push_str(&format!("output line {index}\n"));
    }
    body.push_str("end-marker\n");
    let mut session = codex_session_stub("Chat");
    session.semantic_transcript = vec![
        TranscriptEvent::agent("before"),
        chat_fold_command_event("cmd", "long-command --flag", &body),
    ];
    session.semantic_transcript_version = 1;
    let id = push_chat_fold_session(&mut app, session);
    let _guard = super::super::guarded_fs::forbid_io();
    render_to_buffer(&mut app, 50, 20);

    click_chat_fold(&mut app, id, FoldId::Group(1));
    render_to_buffer(&mut app, 50, 20);
    click_chat_fold(&mut app, id, FoldId::Call(1));
    let buffer = render_to_buffer(&mut app, 50, 20);
    let area = chat_fold_body_area(&app, id);
    let height = usize::from(area.height);
    let range = chat_fold_range(&app, id, FoldId::Call(1));
    assert!(
        range.len() > height && range.len() > 20,
        "{range:?} {height}"
    );
    assert_eq!(codex_session_tab_ref(&app, id).scroll, range.start);
    let text = buffer_to_text(&buffer);
    let top = buffer_row_text(&buffer, area.y, area.x, area.width);
    assert!(top.contains("long-command"), "{top}");
    assert!(text.contains("start-marker"), "{text}");
    assert!(!text.contains("end-marker"), "{text}");
}

#[test]
fn codex_session_follow_tail_keeps_new_output_visible() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 24);
    let text = render_to_text(&mut app, 100, 16);
    assert!(text.contains("codex transcript line 24"));

    append_codex_session_lines(&mut app, tab_id, 25, 32);
    let text = render_to_text(&mut app, 100, 16);

    assert!(text.contains("codex transcript line 32"));
    assert!(!text.contains("codex transcript line 01"));
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);
}

#[test]
fn scrolled_artifact_hits_follow_visible_explanations_after_resize() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let (mut run, path) = single_artifact_recent_task(&root, "plan", "plan.md", "Plan");
    for number in 1..=20 {
        let request = TranscriptRequest::Explain {
            number,
            request_id: uuid::Uuid::new_v4(),
        };
        fs::write(path.with_file_name(request.filename()), "").unwrap();
        run.metadata.step_executions[0]
            .transcripts
            .push(AuxiliaryTranscript {
                request,
                status: TranscriptStatus::Completed,
            });
    }
    let mut app = test_app(root);
    let id = run.metadata.id;
    app.recent_tasks = vec![run];
    app.open_task_tab(id);
    let tab = app.active_tab_id().unwrap();
    app.activate_task_output_index(tab, 22);
    let (tx, _rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let _guard = super::super::guarded_fs::forbid_io();
    for height in [16, 40, 16] {
        let buffer = render_to_buffer(&mut app, 130, height);
        let hit = app
            .layout
            .main_content_hits
            .iter()
            .find(|hit| {
                matches!(hit.kind, MainContentHitKind::TaskOutputArtifact(_))
                    && buffer_row_text(&buffer, hit.area.y, hit.area.x, hit.area.width)
                        .contains("Explain 20")
            })
            .unwrap();
        let area = hit.area;
        app.handle_mouse_event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            area.x,
            area.y,
        ));
        assert_eq!(
            app.task_output_state_for_tab(tab).unwrap().selected_output,
            21
        );
    }
}

#[test]
fn task_output_actions_render_and_ignore_disabled_hits() {
    let (_temp, root) = temp_root();
    take_test_clipboard_text();
    take_test_opened_artifacts_folder();
    let mut app = test_app(root);
    seed_active_task_tab(&mut app, "test");

    let buffer = render_to_buffer(&mut app, 120, 24);
    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);

    assert!(!folder.enabled);
    assert!(!copy.enabled);
    assert_eq!(buffer[(folder.area.x, folder.area.y)].fg, app.palette.muted);
    assert_eq!(buffer[(copy.area.x, copy.area.y)].fg, app.palette.muted);

    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        copy.area.x,
        copy.area.y,
    ));

    assert!(take_test_opened_artifacts_folder().is_none());
    assert!(take_test_clipboard_text().is_none());
    assert!(app.status_message.is_none());
    assert!(app.error_message.is_none());
}

#[test]
fn task_output_actions_open_artifacts_folder_for_step_selection() {
    let (_temp, root) = temp_root();
    take_test_opened_artifacts_folder();
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    let _worktree = retain_step_worktree(&mut run, &root, "data");
    let task_id = run.metadata.id;
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("01-data")).unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = app.active_pane_tab_id().unwrap();
    if let Some(MainTabKind::Task(tab)) = active_tab_kind_mut(&mut app) {
        tab.output.selected = 0;
        tab.output.focus = TaskOutputFocus::List;
    }
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    assert!(folder.enabled);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );
}

#[test]
fn task_output_actions_open_artifacts_folder_and_copy_raw_content() {
    let (_temp, root) = temp_root();
    take_test_clipboard_text();
    take_test_opened_artifacts_folder();
    let raw = "{\"items\":[\"one\",\"two\"]}\n";
    let (mut run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", raw);
    let task_id = run.metadata.id;
    let artifacts_dir = canonical_file_manager_dir(&run.task_dir.join("01-data")).unwrap();
    let task_dir_name = run.task_dir.file_name().unwrap().to_owned();
    run.task_dir = run.task_dir.join("..").join(task_dir_name);
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);

    let folder = task_output_action_hit(&app, TaskOutputAction::OpenArtifactsFolder);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        folder.area.x,
        folder.area.y,
    ));
    assert_eq!(
        take_test_opened_artifacts_folder(),
        Some(artifacts_dir.clone())
    );
    assert_eq!(
        app.status_message.as_deref(),
        Some("opened artifacts folder")
    );

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_opened_artifacts_folder(), Some(artifacts_dir));

    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        copy.area.x,
        copy.area.y,
    ));
    assert_eq!(take_test_clipboard_text().as_deref(), Some(raw));
    assert_eq!(
        app.status_message.as_deref(),
        Some("copied artifact file content")
    );

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
    );
    assert_eq!(take_test_clipboard_text().as_deref(), Some(raw));
}

#[test]
fn task_output_keyboard_actions_report_unavailable_targets() {
    let (_temp, root) = temp_root();
    let (app_tx, _) = test_channels();
    let mut app = test_app(root.clone());
    seed_active_task_tab(&mut app, "test");
    let tab_id = app.active_pane_tab_id().unwrap();

    app.handle_task_output_key(
        tab_id,
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
    );
    assert_eq!(app.error_message.as_deref(), Some("folder unavailable"));

    let (run, _) = single_artifact_recent_task(&root, "data", "artifacts/data.json", "raw\n");
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    if let Some(MainTabKind::Task(tab)) = active_tab_kind_mut(&mut app) {
        tab.output.selected = 0;
        tab.output.focus = TaskOutputFocus::List;
    }
    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &app_tx,
    );

    assert_eq!(
        app.error_message.as_deref(),
        Some("no artifact file selected")
    );
    assert!(take_test_clipboard_text().is_none());
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
}

#[test]
fn task_output_copy_rejects_unreadable_too_large_and_non_utf8_files() {
    let (_temp, root) = temp_root();

    let (run, artifact_path) =
        single_artifact_recent_task(&root, "missing", "artifacts/missing.txt", "raw\n");
    fs::remove_file(artifact_path).unwrap();
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    app.copy_selected_artifact_file(tab_id);
    assert_eq!(
        app.error_message.as_deref(),
        Some("no artifact file selected")
    );

    let too_large = "x".repeat(FILE_SIZE_LIMIT as usize + 1);
    let (run, _) = single_artifact_recent_task(&root, "large", "artifacts/large.txt", &too_large);
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    render_to_text(&mut app, 130, 18);
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    assert!(!copy.enabled);
    app.copy_selected_artifact_file(tab_id);
    assert!(
        app.error_message.as_deref().is_some_and(|message| message
            .starts_with("selected artifact file is too large")
            && message.contains("limit 2.0 MB")),
        "{:?}",
        app.error_message
    );

    let (run, artifact_path) =
        single_artifact_recent_task(&root, "binary", "artifacts/binary.txt", "raw\n");
    fs::write(&artifact_path, [0xff, 0xfe, 0xfd]).unwrap();
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(run.metadata.id);
    let tab_id = app.active_pane_tab_id().unwrap();
    render_to_text(&mut app, 130, 18);
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    assert!(!copy.enabled);
    app.copy_selected_artifact_file(tab_id);
    assert_eq!(
        app.error_message.as_deref(),
        Some("selected artifact file is not valid UTF-8")
    );
}

#[test]
fn task_output_browser_hides_steps_without_execution_evidence() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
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
        },
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
            status: StepStatus::Pending,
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
        },
        StepTaskMetadata {
            id: "tests".to_owned(),
            harness: None,
            mode: StepMode::ReadOnly,
            status: StepStatus::Skipped,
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
        },
        StepTaskMetadata {
            id: "review".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Pending,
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
        },
    ];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "# Plan\n- only executed step")
        .unwrap();
    write_test_latest_execution_transcript(
        &store,
        "\n=== Harness attempt ===\nstep: plan\n\nHarness output:\n\n",
    );
    let task_id = metadata.id;
    let run = RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    };

    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let text = render_to_text(&mut app, 110, 24);

    assert!(text.contains("plan.md"), "{text}");
    assert!(text.contains("only executed step"), "{text}");
    assert!(!text.contains("v implement"), "{text}");
    assert!(!text.contains("> implement"), "{text}");
    assert!(!text.contains("v tests"), "{text}");
    assert!(!text.contains("> tests"), "{text}");
    assert!(!text.contains("v review"), "{text}");
    assert!(!text.contains("> review"), "{text}");
    let state = app
        .task_output_state_for_tab(app.active_pane_tab_id().unwrap())
        .unwrap();
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::File { path, .. }) if path.ends_with("plan.md")
    ));
}

#[test]
fn task_output_browser_scrolls_pretty_json_artifact_rendering() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "data".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/data.json".to_owned()),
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
    let minified = format!(
        "{{\"items\":[{}]}}",
        (0..80)
            .map(|index| format!("\"json line {index}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    write_test_raw_artifact(&store, "data", &minified);
    write_test_latest_execution_transcript(&store, "transcript\n");
    let task_id = metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    let output_index = app
        .task_output_state_for_tab(tab_id)
        .unwrap()
        .entries
        .iter()
        .position(
            |entry| matches!(entry, TaskOutputEntry::File { label, .. } if label == "output.json"),
        )
        .unwrap();
    app.activate_task_output_index(tab_id, output_index);
    render_to_text(&mut app, 130, 18);

    app.handle_tabbed_task_details_key(
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        &app_tx,
    );

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.output.content_scroll > 0
    ));
}

#[test]
fn task_output_caches_clear_on_tab_close_and_force_remove() {
    let (_temp, root) = temp_root();
    let (run, _) = single_artifact_recent_task(
        &root,
        "data",
        "artifacts/data.json",
        "{\"items\":[\"one\",\"two\"]}\n",
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run.clone()];
    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let tab_id = app.active_pane_tab_id().unwrap();
    assert!(app.task_output_entries_cache.contains_key(&tab_id));
    assert!(app.task_artifact_preview_cache.contains_key(&tab_id));

    app.close_active_tab();
    assert!(!app.task_output_entries_cache.contains_key(&tab_id));
    assert!(!app.task_artifact_preview_cache.contains_key(&tab_id));

    app.open_task_tab(task_id);
    render_to_text(&mut app, 130, 18);
    let forced_tab_id = app.active_pane_tab_id().unwrap();
    assert!(app.task_output_entries_cache.contains_key(&forced_tab_id));
    assert!(app.task_artifact_preview_cache.contains_key(&forced_tab_id));

    app.force_remove_tab_by_id(forced_tab_id);
    assert!(!app.task_output_entries_cache.contains_key(&forced_tab_id));
    assert!(!app.task_artifact_preview_cache.contains_key(&forced_tab_id));
}

#[test]
fn task_output_browser_compact_mode_switches_between_list_and_content() {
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
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    store
        .write_markdown_artifact("plan", "# Narrow Artifact")
        .unwrap();
    let task_id = metadata.id;
    let (app_tx, _) = test_channels();
    let mut app = test_app(root);
    app.set_side_panel_visible(true);
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    app.open_task_tab(task_id);
    let buffer = render_to_buffer(&mut app, 90, 18);
    let text = buffer_to_text(&buffer);
    let tab_id = app.active_pane_tab_id().unwrap();
    let preview_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("compact content area");
    let copy = task_output_action_hit(&app, TaskOutputAction::CopySelectedArtifactFile);
    assert!(text.contains("Narrow Artifact"));
    assert!(
        app.layout
            .task_output_action_hits
            .iter()
            .all(|hit| hit.action != TaskOutputAction::OpenArtifactsFolder)
    );
    assert_eq!(
        copy.area.x.saturating_add(copy.area.width),
        preview_area
            .x
            .saturating_add(preview_area.width)
            .saturating_sub(1)
    );
    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &app_tx);

    let buffer = render_to_buffer(&mut app, 90, 18);
    let text = buffer_to_text(&buffer);

    assert!(text.contains("Artifacts"));
    assert!(text.contains("plan"));
    assert!(text.contains("plan.md"));
    assert!(!text.contains("artifacts/plan.md"));
    assert!(!text.contains("Narrow Artifact"));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(tab)) if tab.output.focus == TaskOutputFocus::List
    ));

    app.handle_tabbed_task_details_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &app_tx);
    let text = render_to_text(&mut app, 90, 18);
    assert!(text.contains("Narrow Artifact"));
}

#[test]
fn live_new_output_activates_its_split_pane_and_resumes_following() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, tab_id) = seed_active_task_tab(&mut app, "test");
    let append = |app: &mut TuiApp, text: String| {
        app.handle_task_event(
            task_key,
            TaskEvent::Harness(
                crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                    step_id: "implement".into(),
                    event: TranscriptEvent::agent(text),
                },
            ),
        );
    };
    append(&mut app, "earlier\n".repeat(70));
    render_to_text(&mut app, 180, 26);
    app.split_active_pane_right();
    render_to_text(&mut app, 180, 26);
    app.scroll_task_transcript_by_id(tab_id, -1, 12);
    render_to_text(&mut app, 180, 26);
    assert!(app.layout.new_output_hits.is_empty());
    let other = app.tabs.iter().find(|tab| tab.id != tab_id).unwrap().id;
    app.activate_tab_by_id(other);
    append(&mut app, "latest line".into());
    let paused = render_to_text(&mut app, 180, 26);
    assert!(paused.contains("New output"), "{paused}");
    let (label, target, _) = app.layout.new_output_hits[0];
    assert_eq!(target, tab_id);
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        label.x,
        label.y,
    ));
    assert_eq!(app.active_pane_tab_id(), Some(tab_id));
    assert!(render_to_text(&mut app, 180, 26).contains("latest line"));
    assert!(app.layout.new_output_hits.is_empty());
    append(&mut app, "\nfollowing line".into());
    assert!(render_to_text(&mut app, 180, 26).contains("following line"));
}

#[test]
fn active_task_tab_with_visible_terminal_output_renders_terminal_content() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stdout {
                step_id: "plan".to_owned(),
                chunk: "visible stdout\r\n".to_owned(),
            },
        ),
    }));
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Event {
        task_key,
        event: crate::task_runner::TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::Stderr {
                step_id: "plan".to_owned(),
                chunk: "visible stderr\r\n".to_owned(),
            },
        ),
    }));

    let text = render_to_text(&mut app, 100, 30);

    assert!(text.contains("visible stdout"));
    assert!(text.contains("visible stderr"));
    assert!(!text.contains(ACTIVE_TASK_STARTING_PLACEHOLDER));
}

#[test]
fn active_task_output_untouched_tab_follows_next_running_step() {
    let (_temp, root) = temp_root();
    let (run, store) = active_transcript_recent_task(
        &root,
        &[
            ("plan", StepStatus::Running),
            ("implement", StepStatus::Pending),
        ],
    );
    write_test_execution_transcript(&store, "plan", "plan default transcript\n");
    write_test_execution_transcript(&store, "implement", "implement followed transcript\n");
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    attach_active_task_tab_to_recent_task(&mut app, task_key, run);
    render_to_text(&mut app, 120, 30);
    let state = app
        .task_output_state_for_tab(app.active_pane_tab_id().unwrap())
        .unwrap();
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::LiveTranscript { step_id, .. }) if step_id == "plan"
    ));

    if let Some(run) = app.recent_tasks.first_mut() {
        run.metadata.steps[0].status = StepStatus::Completed;
        run.metadata.steps[1].status = StepStatus::Running;
    }
    render_to_text(&mut app, 120, 30);
    let state = app
        .task_output_state_for_tab(app.active_pane_tab_id().unwrap())
        .unwrap();
    assert!(matches!(
        state.entries.get(state.selected_output),
        Some(TaskOutputEntry::LiveTranscript { step_id, .. }) if step_id == "implement"
    ));
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab)) if !tab.output_selection_locked
    ));
}

#[test]
fn active_task_output_mouse_selection_uses_rendered_default_tree() {
    let (_temp, root) = temp_root();
    let mut metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Running;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some("artifacts/implement.json".to_owned()),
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
    store
        .write_prompt("implement", "selectable prompt body")
        .unwrap();
    fs::write(
        store.artifact_path("implement"),
        "{\"summary\":\"artifact\"}\n",
    )
    .unwrap();
    let task_id = metadata.id;
    let mut app = test_app(root);
    let (task_key, _) = seed_active_task_tab(&mut app, "test");
    app.recent_tasks = vec![RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }];
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(&mut app) {
        tab.task_id = Some(task_id);
    }
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(store.root().to_path_buf());
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("prompt.md"), "{text}");
    assert!(text.contains("output.json"), "{text}");
    let tab_id = app.active_pane_tab_id().unwrap();
    app.handle_task_output_key(tab_id, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let text = render_to_text(&mut app, 120, 30);
    assert!(text.contains("artifact"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab))
            if tab.output.expanded_folders.is_empty() && !tab.output_selection_locked
    ));

    let prompt = main_hit(&app, |kind| {
        matches!(kind, MainContentHitKind::TaskOutputArtifact(2))
    });
    app.handle_mouse_event(mouse(
        MouseEventKind::Down(MouseButton::Left),
        prompt.area.x,
        prompt.area.y,
    ));
    let text = render_to_text(&mut app, 120, 30);

    assert!(text.contains("selectable prompt body"), "{text}");
    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::ActiveTask(tab))
            if tab.output_selection_locked
                && tab.output.selected == 2
                && tab.output.expanded_folders.contains("exec:1")
    ));
}

#[test]
fn interactive_chat_border_usage_falls_back_like_artifacts_at_narrow_widths() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    clear_startup_tab(&mut app);
    app.set_side_panel_visible(false);
    let mut tab = codex_session_stub("Codex");
    tab.status = CodexSessionStatus::Idle;
    tab.active_turn_generation = None;
    tab.harness = InteractiveHarness::OpenCode;
    let session_id = tab.session_id;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(tab)));
    app.activate_tab_by_id(tab_id);
    app.focus_pane = FocusPane::Main;
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::OpenCode,
        "Codex".into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        tab_id,
    );
    record.id = session_id;
    push_reported_usage_turn(
        &mut record,
        InteractiveSessionTurnStatus::Completed,
        0.20,
        10200,
        2300,
        8000,
    );
    app.interactive_sessions.push(record);

    let wide = render_to_buffer(&mut app, 140, 24);
    let (border, _, content) = chat_border_and_tab_strip(&app, &wide, tab_id);
    assert_chat_border_usage(
        &wide,
        content,
        &border,
        "$0.20 · 10.2k in · 2.3k out · 8.0k cached",
    );
    let frame_width = 140 - content.width;
    for (content_width, expected) in [
        (43, Some("$0.20 · 10.2k in · 2.3k out · 8.0k cached")),
        (29, Some("$0.20 · 10.2k in · 2.3k out")),
        (22, Some("$0.20 · 12.5k tokens")),
        (7, Some("$0.20")),
        (6, None),
    ] {
        let buffer = render_to_buffer(&mut app, content_width + frame_width, 24);
        let (border, _, content) = chat_border_and_tab_strip(&app, &buffer, tab_id);
        assert_eq!(content.width, content_width);
        match expected {
            Some(expected) => assert_chat_border_usage(&buffer, content, &border, expected),
            None => assert_plain_chat_border(&buffer, content, &border),
        }
    }
}

#[test]
fn codex_session_notices_after_folded_output_start_a_paragraph() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    clear_startup_tab(&mut app);
    let command = |method: &str| {
        TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), "")
            .with_item_id(Some("run".into()))
    };
    let failed = CodexSessionEvent::Failed {
        error: "Reply failed.".into(),
    };
    for (event, notice) in [
        (failed, "Reply failed."),
        (CodexSessionEvent::Stopped, "Reply stopped."),
    ] {
        let mut session = codex_session_stub("Codex session");
        session.ask = Some(super::super::ask_chat::AskKey {
            task: session.session_id,
            sequence: 1,
        });
        session.semantic_transcript = vec![
            command("item/started"),
            TranscriptEvent::agent("Checking"),
            command("item/completed"),
        ];
        let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
        app.handle_codex_session_event_with_sender(tab_id, 1, event, None);
        let events = &codex_session_tab_ref(&app, tab_id).semantic_transcript;
        let rendered = render_semantic_transcript(events, &Default::default(), Default::default());
        let text = rendered.text.to_string();
        assert!(text.contains(&format!("Checking\n\n{notice}")), "{text}");
    }
}

#[test]
fn codex_session_folded_output_keeps_agent_text_on_resize_and_copy() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    let mut session = codex_session_stub("Codex session");
    // Compare the finished transcript without a ticking tab spinner between renders.
    session.status = CodexSessionStatus::Idle;
    session.active_turn_generation = None;
    let command = |method: &str| {
        TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), "")
            .with_item_id(Some("run".into()))
    };
    session.semantic_transcript = vec![
        command("item/started"),
        TranscriptEvent::agent("The first 119 cases passed. The run has reached the Ker"),
        command("item/completed").with_status(Some("exit 0".into())),
        TranscriptEvent::agent("beros sample cases. [Notes](src/README.md#L319)"),
    ];
    app.focus_pane = FocusPane::Main;
    let id = app.push_tab(MainTabKind::CodexSession(Box::new(session)));
    for width in [140, 60, 28, 140] {
        {
            let _guard = super::super::guarded_fs::forbid_io();
            let first = render_to_text(&mut app, width, 24);
            let cold = codex_session_cache_snapshot(&app, id);
            assert_eq!(render_to_text(&mut app, width, 24), first);
            assert_eq!(codex_session_cache_snapshot(&app, id), cold);
        }
        app.handle_key(ctrl_key('a'), &app_tx, &log_tx).unwrap();
        app.handle_key(ctrl_key('c'), &app_tx, &log_tx).unwrap();
        let copied = take_test_clipboard_text().unwrap();
        assert!(
            copied.ends_with(
                "The first 119 cases passed. The run has reached the Kerberos sample cases. [Notes](src/README.md#L319)"
            ),
            "{copied}"
        );
    }
}

#[test]
fn codex_session_selection_pauses_follow_tail_while_output_arrives() {
    let (_temp, root) = temp_root();
    let (mut app, app_tx, log_tx) = test_app_with_channels(root);
    clear_startup_tab(&mut app);
    app.focus_pane = FocusPane::Main;
    let tab_id = app.push_tab(MainTabKind::CodexSession(Box::new(codex_session_stub(
        "Codex session",
    ))));
    append_codex_session_lines(&mut app, tab_id, 1, 30);
    render_to_text(&mut app, 100, 12);
    let body = app.layout.codex_session_transcript_body_hits[0];
    let scroll_before = codex_session_tab_ref(&app, tab_id).scroll;
    assert!(codex_session_tab_ref(&app, tab_id).follow_tail);

    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.area.x,
            body.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    assert!(!codex_session_tab_ref(&app, tab_id).follow_tail);

    append_codex_session_lines(&mut app, tab_id, 31, 35);
    render_to_text(&mut app, 100, 12);

    assert_eq!(codex_session_tab_ref(&app, tab_id).scroll, scroll_before);
}

#[test]
fn process_exit_drains_buffered_output_before_status_render() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root);
    let tab_id = app.next_tab_id;
    let tab = process_stub(&app.base_dir, "terminal command");
    app.push_tab_with_id(tab_id, MainTabKind::Process(Box::new(tab)));
    let buffer = match &app.tabs.last().unwrap().kind {
        MainTabKind::Process(tab) => tab.output_buffer.clone(),
        _ => panic!("expected process tab"),
    };
    push_shared_output(&buffer, b"final process output\r\n");

    app.handle_tui_message(TuiMessage::ProcessExited {
        tab_id,
        result: Ok(PtyExit {
            code: 9,
            signal: None,
            success: false,
        }),
    });

    let text = render_to_text(&mut app, 100, 20);
    assert!(text.contains("final process output"), "{text}");
    assert!(text.contains("exit: code 9"), "{text}");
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
fn process_output_replies_to_cursor_position_query() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let written = Arc::new(Mutex::new(Vec::new()));
    let mut tab = process_stub(&root, "terminal");
    tab.writer = Some(recording_writer(written.clone()));
    let tab_id = app.push_tab(MainTabKind::Process(Box::new(tab)));

    let buffer = process_tab_ref(&app, tab_id).output_buffer.clone();
    push_shared_output(&buffer, b"ready\x1b[6n");
    app.handle_tui_message(TuiMessage::Session(TuiSessionMessage::OutputReady(
        TuiSessionOutputTarget::Process { tab_id },
    )));

    assert_eq!(&*written.lock().unwrap(), b"\x1b[1;6R");
}

#[test]
fn agent_progress_survives_detach_resets_on_retry_and_stays_out_of_artifacts() {
    use crate::agent_progress::{Context, Entry, Status, Update, acp_tool};
    use crate::harness_adapters::HarnessStreamEvent;
    let (_temp, root) = temp_root();
    // Keep viewport dimensions comparable across tab changes.
    write_tui_config(&root, r#"{"panes":{"max_auto_open":1}}"#);
    let mut app = test_app(root.clone());
    let (key, id) = seed_detached_active_task(&mut app, &root, "implement");
    let report = |app: &mut TuiApp, step: &str| {
        app.handle_task_event(
            key,
            TaskEvent::Harness(HarnessStreamEvent::Progress {
                step_id: step.into(),
                update: Update::Context(Some(Context {
                    used: 42000,
                    capacity: None,
                })),
            }),
        );
    };
    send_step_started(&mut app, key, id);
    report(&mut app, "step");
    assert!(app.active_tasks[&key].progress.context.is_some());
    send_step_started(&mut app, key, id);
    report(&mut app, "old");
    assert!(app.active_tasks[&key].progress.context.is_none());
    // Use the runtime's background artifact loader for guarded repaints.
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(tx);
    let dashboard = app.open_dashboard_task_output_tab(id).unwrap();
    assert!(!render_to_text(&mut app, 120, 32).contains("Ctx 42k"));
    while let Ok(message) = rx.try_recv() {
        app.handle_tui_message(message);
    }
    let height = app.task_output_content_viewport_height(dashboard);
    let assert_artifacts = |app: &mut TuiApp, tab_id| {
        assert!(matches!(
            app.tab_by_id(tab_id).unwrap().kind,
            MainTabKind::Task(_)
        ));
        let _guard = super::super::guarded_fs::forbid_io();
        for _ in 0..2 {
            let text = render_to_text(app, 120, 32);
            for label in ["Ctx ", "Checklist", "Agents 1", "Agent Progress"] {
                assert!(!text.contains(label), "{text}");
            }
            assert_eq!(app.task_output_content_viewport_height(tab_id), height);
            assert!(app.layout.progress_hits.is_empty());
            assert!(app.progress_dialog.is_none());
            assert!(
                !app.palette_entries("")
                    .iter()
                    .any(|entry| entry.label == "Agent Progress")
            );
        }
    };
    report(&mut app, "step");
    assert_artifacts(&mut app, dashboard);
    let progress = &mut app.active_tasks.get_mut(&key).unwrap().progress;
    progress.context.as_mut().unwrap().capacity = Some(200000);
    progress.apply(Update::Checklist(vec![Entry {
        status: Status::Active,
        text: "Working".into(),
    }]));
    progress.apply(acp_tool("child", &serde_json::json!({"name":"subagent"}), false).unwrap());
    let browser = app.push_tab(MainTabKind::Task(TaskTab::output(id)));
    assert_artifacts(&mut app, browser);
    app.close_active_tab();
    app.open_or_focus_active_task_output(key);
    let first = app.active_pane_tab_id().unwrap();
    let second = app.push_tab(MainTabKind::ActiveTask(
        super::super::tasks::active_task_tab(Some(key), "implement".into(), Some(id)),
    ));
    app.active_tasks.get_mut(&key).unwrap().tab_id = Some(second);
    let text = render_to_text(&mut app, 120, 32);
    assert!(
        text.contains("Ctx 21% · Checklist 0/1 · Working  Agents 1"),
        "{text}"
    );
    assert_eq!(app.task_output_content_viewport_height(second), height - 1);
    assert_eq!(app.layout.progress_hits[0].1, second);
    app.progress_dialog = Some((second, 0));
    assert!(render_to_text(&mut app, 120, 32).contains("Agent Progress"));
    app.replace_active_task_tab(key, id);
    app.active_tasks.remove(&key);
    assert_artifacts(&mut app, second);
    app.close_active_tab();
    app.activate_tab_by_id(first);
    assert_artifacts(&mut app, first);
    app.close_active_tab();
    app.activate_tab_by_id(dashboard);
    assert_artifacts(&mut app, dashboard);
    app.close_active_tab();
    let reopened = app.push_tab(MainTabKind::Task(TaskTab::output(id)));
    assert_artifacts(&mut app, reopened);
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
