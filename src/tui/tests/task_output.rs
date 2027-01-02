use super::*;
use crate::tui::composer::steering::Action as SteeringAction;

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

fn transcript_header_test_request(
    owner: u32,
    step_id: &str,
    model: &str,
    effort: &str,
) -> crate::artifacts::ModelRequest {
    use crate::artifacts::{
        HarnessInvocationStatus, ModelRequest, ModelSelection, SelectionEvidence,
        SelectionOrigin::Profile,
    };
    ModelRequest {
        owner,
        index: 1,
        status: HarnessInvocationStatus::Completed,
        selection: ModelSelection {
            disabled: false,
            step: step_id.into(),
            role: (step_id == "plan").then_some(HarnessRole::WorkflowPlan),
            plan: None,
            difficulty: None,
            manual: false,
            harness: HarnessKind::Codex,
            model: Some(model.into()),
            effort: Some(effort.into()),
            provider_origin: Profile,
            model_origin: Profile,
            effort_origin: Profile,
            fallback: None,
            rework: None,
        },
        evidence: Some(SelectionEvidence {
            provider: Some(HarnessKind::Codex),
            model: Some(model.into()),
            model_id: Some(model.into()),
            effort: Some(effort.into()),
            ..Default::default()
        }),
    }
}

fn transcript_header_task(
    root: &Utf8Path,
    workflow_id: &str,
    step_id: &str,
    running: bool,
    attempts: u32,
    models: &[(&str, &str)],
) -> RecentTask {
    let now = OffsetDateTime::now_utc();
    let mut metadata = TaskMetadata::new(
        workflow_id,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "header task".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = if running {
        TaskStatus::Running
    } else {
        TaskStatus::Completed
    };
    metadata.steps = vec![StepTaskMetadata {
        id: step_id.to_owned(),
        harness: Some(HarnessKind::Codex),
        mode: StepMode::ReadOnly,
        status: if running {
            StepStatus::Running
        } else {
            StepStatus::Completed
        },
        pending_question: None,
        attempts,
        worktree: None,
        artifact: (step_id == "ask" && !running).then(|| format!("{step_id}.md")),
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: Some(now),
        completed_at: if running { None } else { Some(now) },
    }];
    record_test_step_executions(&mut metadata);
    for (index, execution) in metadata.step_executions.iter_mut().enumerate() {
        let (model, effort) = models
            .get(index)
            .copied()
            .unwrap_or(("gpt-6.3-astra", "high"));
        execution.requests.push(transcript_header_test_request(
            execution.sequence,
            step_id,
            model,
            effort,
        ));
        if step_id == "plan" && !running {
            execution
                .transcripts
                .push(crate::artifacts::AuxiliaryTranscript {
                    request: crate::artifacts::TranscriptRequest::Classification {
                        invocation: 1,
                        filename: crate::artifacts::ClassificationFilename::LegacyTranscript,
                    },
                    status: crate::artifacts::TranscriptStatus::Completed,
                });
            execution
                .transcripts
                .push(crate::artifacts::AuxiliaryTranscript {
                    request: crate::artifacts::TranscriptRequest::Explain {
                        number: 1,
                        request_id: uuid::Uuid::new_v4(),
                    },
                    status: crate::artifacts::TranscriptStatus::Completed,
                });
        }
    }
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let metadata = store.read_metadata().unwrap();
    for execution in &metadata.step_executions {
        let dir = store.root().join(&execution.execution_dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("prompt.md"), "# Prompt\n\nprompt body\n").unwrap();
        fs::write(
            dir.join("transcript.md"),
            format!("# Transcript\n\nTRANSCRIPT BODY {}\n", execution.sequence),
        )
        .unwrap();
        fs::write(dir.join("plan.md"), "# Plan\n\nplan body\n").unwrap();
        if step_id == "plan" {
            fs::write(
                dir.join("classification-transcript.md"),
                "# Classification\n\nCLASSIFICATION BODY\n",
            )
            .unwrap();
            fs::write(
                dir.join("explain-01-transcript.md"),
                "# Explain\n\nEXPLAIN BODY\n",
            )
            .unwrap();
        }
        if step_id == "ask" {
            fs::write(
                dir.join("output.md"),
                format!("ASK OUTPUT {}", execution.sequence),
            )
            .unwrap();
        }
    }
    RecentTask {
        metadata,
        task_dir: store.root().to_path_buf(),
    }
}

fn transcript_header_tokens() -> StepUsageMetrics {
    StepUsageMetrics {
        tokens_read: 1_200_000,
        tokens_written: 25_120,
        tokens_cached: 60_000,
        ..Default::default()
    }
}

fn seed_transcript_usage(
    app: &mut TuiApp,
    task_id: uuid::Uuid,
    path: &str,
    tokens: StepUsageMetrics,
) {
    let projection = app.dashboard_task_projections.entry(task_id).or_default();
    projection.transcripts.insert(
        path.to_owned(),
        crate::tui::projections::TranscriptUsage {
            tokens,
            cost: crate::tui::task_cost::UsageCostResult::default(),
        },
    );
}

fn select_task_output_entry(
    app: &mut TuiApp,
    tab_id: u64,
    predicate: impl Fn(&TaskOutputEntry) -> bool,
) {
    app.task_output_entries_cache.remove(&tab_id);
    if let Some(tab) = app.tab_mut_by_id(tab_id)
        && let MainTabKind::Task(run) = &mut tab.kind
    {
        for sequence in 1..=8 {
            run.output
                .expanded_folders
                .insert(format!("exec:{sequence}"));
        }
        run.output.focus = TaskOutputFocus::Content;
    }
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    let index = state
        .entries
        .iter()
        .position(predicate)
        .unwrap_or_else(|| panic!("missing task output entry in {:?}", state.entries));
    let key = state.entries[index].selection_key();
    if let Some(tab) = app.tab_mut_by_id(tab_id)
        && let MainTabKind::Task(run) = &mut tab.kind
    {
        run.output.selected = index;
        run.output.selected_key = Some(key);
    }
}

fn task_output_panel_rect(app: &TuiApp, tab_id: u64) -> Rect {
    let hit = app
        .layout
        .main_content_hits
        .iter()
        .find(|hit| {
            hit.tab_id == tab_id && matches!(hit.kind, MainContentHitKind::TaskOutputContent)
        })
        .expect("task output content hit");
    Rect {
        x: hit.area.x.saturating_sub(1),
        y: hit.area.y.saturating_sub(1),
        width: hit.area.width.saturating_add(2),
        height: hit.area.height.saturating_add(2),
    }
}

fn row_fragment_column(row: &str, fragment: &str) -> Option<u16> {
    let byte = row.find(fragment)?;
    Some(UnicodeWidthStr::width(&row[..byte]) as u16)
}

fn task_output_action_hit(
    app: &TuiApp,
    tab_id: u64,
    action: TaskOutputAction,
) -> Option<TaskOutputActionHit> {
    app.layout
        .task_output_action_hits
        .iter()
        .find_map(|hit| (hit.tab_id == tab_id && hit.action == action).then_some(*hit))
}

fn assert_centered_model_header(
    app: &TuiApp,
    buffer: &Buffer,
    panel: Rect,
    tab_id: u64,
    title: &str,
    padded_model: &str,
    usage: Option<&str>,
) -> u16 {
    let row = buffer_row_text(buffer, panel.y, panel.x, panel.width);
    assert!(row.contains(title), "{row:?}");
    let model_col = row_fragment_column(&row, padded_model)
        .unwrap_or_else(|| panic!("{padded_model:?} missing from {row:?}"));
    let copy = task_output_action_hit(app, tab_id, TaskOutputAction::CopySelectedArtifactFile)
        .expect("copy action hit");
    let mut right_start = copy.area.x.saturating_sub(panel.x);
    if let Some(usage) = usage {
        let usage_col = row_fragment_column(&row, usage)
            .unwrap_or_else(|| panic!("{usage:?} missing from {row:?}"));
        right_start = right_start.min(usage_col);
    }
    if let Some(continue_hit) = task_output_action_hit(app, tab_id, TaskOutputAction::Continue) {
        right_start = right_start.min(continue_hit.area.x.saturating_sub(panel.x));
    }
    let left_end = 1 + UnicodeWidthStr::width(title) as u16;
    let gap = right_start.saturating_sub(left_end);
    let padded_width = UnicodeWidthStr::width(padded_model) as u16;
    let expected = left_end + (gap - padded_width) / 2;
    assert_eq!(
        model_col, expected,
        "model header not centered: row={row:?} panel={panel:?} left_end={left_end} right_start={right_start} gap={gap}"
    );
    assert!(
        gap >= padded_width + 2,
        "model header lacks border padding: {row:?}"
    );
    assert_eq!(
        buffer[(panel.x + left_end, panel.y)].symbol(),
        "─",
        "border cell after title was overwritten: {row:?}"
    );
    assert_eq!(
        buffer[(panel.x + model_col - 1, panel.y)].symbol(),
        "─",
        "model header lacks a left border cell: {row:?}"
    );
    assert_eq!(
        buffer[(panel.x + model_col + padded_width, panel.y)].symbol(),
        "─",
        "model header lacks a right border cell: {row:?}"
    );
    let cell = &buffer[(panel.x + model_col, panel.y)];
    assert_eq!(cell.fg, app.palette.muted, "model header style: {cell:?}");
    model_col
}

#[test]
fn artifacts_top_border_centers_live_transcript_model_header() {
    let (_temp, root) = temp_root();
    let run = transcript_header_task(&root, "test", "plan", true, 1, &[("gpt-6.3-astra", "high")]);
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    seed_transcript_usage(
        &mut app,
        task_id,
        "01-plan/transcript.md",
        transcript_header_tokens(),
    );
    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);
    select_task_output_entry(&mut app, tab_id, |entry| {
        matches!(
            entry,
            TaskOutputEntry::LiveTranscript {
                path: Some(path),
                ..
            } if path == "01-plan/transcript.md"
        )
    });
    let buffer = render_to_buffer(&mut app, 200, 40);
    let panel = task_output_panel_rect(&app, tab_id);
    let usage = "1.2M in · 25.1k out · 60.0k cached";
    let model_col = assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "Transcript",
        " Codex / Astra 6.3 / High ",
        Some(usage),
    );
    let top_row = buffer_row_text(&buffer, panel.y, panel.x, panel.width);
    assert_eq!(
        top_row.matches("Codex / Astra 6.3 / High").count(),
        1,
        "{top_row:?}"
    );
    let body_y = panel.y + 1;
    let body = buffer_row_text(&buffer, body_y, panel.x + 1, panel.width.saturating_sub(2));
    assert!(
        !body.contains("Codex / Astra 6.3 / High"),
        "model summary leaked into body: {body:?}"
    );
    assert!(
        body.contains("Transcript") || body.contains("TRANSCRIPT BODY 1"),
        "body does not start with transcript content: {body:?} at {model_col}"
    );
}

#[test]
fn artifacts_top_border_uses_each_saved_transcript_attempt_summary() {
    let (_temp, root) = temp_root();
    let run = transcript_header_task(
        &root,
        "test",
        "plan",
        false,
        2,
        &[("gpt-6.3-astra", "high"), ("gpt-5.4-sol", "medium")],
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);

    select_task_output_entry(&mut app, tab_id, |entry| {
        matches!(
            entry,
            TaskOutputEntry::File { label, path, .. }
                if label == "transcript.md" && path == "02-plan/transcript.md"
        )
    });
    let buffer = render_to_buffer(&mut app, 120, 40);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Codex / Sol 5.4 / Medium ",
        None,
    );

    select_task_output_entry(&mut app, tab_id, |entry| {
        matches!(
            entry,
            TaskOutputEntry::File { label, path, .. }
                if label == "transcript.md" && path == "01-plan/transcript.md"
        )
    });
    let buffer = render_to_buffer(&mut app, 120, 40);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Codex / Astra 6.3 / High ",
        None,
    );
}

#[test]
fn artifacts_top_border_omits_model_header_for_non_transcript_entries() {
    let (_temp, root) = temp_root();
    let run = transcript_header_task(
        &root,
        "test",
        "plan",
        false,
        1,
        &[("gpt-6.3-astra", "high")],
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);
    for predicate in [
        Box::new(|entry: &TaskOutputEntry| {
            matches!(
                entry,
                TaskOutputEntry::File { label, path, .. }
                    if label == "plan.md" && path == "01-plan/plan.md"
            )
        }) as Box<dyn Fn(&TaskOutputEntry) -> bool>,
        Box::new(|entry| {
            matches!(
                entry,
                TaskOutputEntry::File { label, path, .. }
                    if label == "prompt.md" && path == "01-plan/prompt.md"
            )
        }),
        Box::new(|entry| {
            matches!(
                entry,
                TaskOutputEntry::File { label, path, .. }
                    if label == "classification-transcript.md"
                        && path == "01-plan/classification-transcript.md"
            )
        }),
        Box::new(|entry| {
            matches!(
                entry,
                TaskOutputEntry::File { label, path, .. }
                    if label == "Explain 01" && path == "01-plan/explain-01-transcript.md"
            )
        }),
    ] {
        select_task_output_entry(&mut app, tab_id, |entry| predicate(entry));
        let buffer = render_to_buffer(&mut app, 120, 40);
        let panel = task_output_panel_rect(&app, tab_id);
        let row = buffer_row_text(&buffer, panel.y, panel.x, panel.width);
        assert!(!row.contains("Codex"), "{row:?}");
        assert!(!row.contains("Astra 6.3"), "{row:?}");
        assert!(!row.contains("/ High"), "{row:?}");
    }
}

#[test]
fn artifacts_top_border_centers_before_copy_and_continue() {
    let (_temp, root) = temp_root();
    let run = transcript_header_task(
        &root,
        "test",
        "plan",
        false,
        1,
        &[("gpt-6.3-astra", "high")],
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root.clone());
    app.recent_tasks = vec![run];
    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);
    select_task_output_entry(&mut app, tab_id, |entry| {
        matches!(
            entry,
            TaskOutputEntry::File { label, path, .. }
                if label == "transcript.md" && path == "01-plan/transcript.md"
        )
    });
    let buffer = render_to_buffer(&mut app, 120, 40);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Codex / Astra 6.3 / High ",
        None,
    );

    let ask = transcript_header_task(
        &root,
        crate::workflows::ASK_WORKFLOW_ID,
        "ask",
        false,
        1,
        &[("gpt-6.3-astra", "high")],
    );
    let ask_id = ask.metadata.id;
    app.recent_tasks = vec![ask];
    seed_transcript_usage(
        &mut app,
        ask_id,
        "01-ask/transcript.md",
        transcript_header_tokens(),
    );
    app.open_task_tab(ask_id);
    let ask_tab = active_tab_id(&app);
    select_task_output_entry(&mut app, ask_tab, |entry| {
        matches!(
            entry,
            TaskOutputEntry::File { label, path, .. }
                if label == "transcript.md" && path == "01-ask/transcript.md"
        )
    });
    let buffer = render_to_buffer(&mut app, 200, 40);
    let panel = task_output_panel_rect(&app, ask_tab);
    let continue_hit = task_output_action_hit(&app, ask_tab, TaskOutputAction::Continue)
        .expect("Ask artifact renders Continue");
    let model_col = assert_centered_model_header(
        &app,
        &buffer,
        panel,
        ask_tab,
        "ask/transcript.md",
        " Codex / Astra 6.3 / High ",
        Some("1.2M in · 25.1k out · 60.0k cached"),
    );
    let model_end =
        panel.x + model_col + UnicodeWidthStr::width(" Codex / Astra 6.3 / High ") as u16;
    assert!(model_end < continue_hit.area.x, "model overlaps Continue");
    assert!(
        continue_hit.area.x >= panel.x
            && continue_hit.area.right() <= panel.right().saturating_sub(1)
    );

    if let Some(tab) = app.tab_mut_by_id(ask_tab)
        && let MainTabKind::Task(run) = &mut tab.kind
    {
        run.output.selected_key = None;
    }
    app.dashboard_task_projections
        .entry(ask_id)
        .or_default()
        .transcripts
        .clear();
    app.task_output_entries_cache.remove(&ask_tab);
    let buffer = render_to_buffer(&mut app, 200, 40);
    let panel = task_output_panel_rect(&app, ask_tab);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        ask_tab,
        "ask/transcript.md",
        " Codex / Astra 6.3 / High ",
        None,
    );
}

#[test]
fn artifacts_top_border_balances_usage_and_degrades_cleanly_at_narrow_widths() {
    let (_temp, root) = temp_root();
    let run = transcript_header_task(
        &root,
        "test",
        "plan",
        false,
        1,
        &[("gpt-6.3-astra", "high")],
    );
    let task_id = run.metadata.id;
    let mut app = test_app(root);
    app.recent_tasks = vec![run];
    seed_transcript_usage(
        &mut app,
        task_id,
        "01-plan/transcript.md",
        transcript_header_tokens(),
    );
    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);
    select_task_output_entry(&mut app, tab_id, |entry| {
        matches!(
            entry,
            TaskOutputEntry::File { label, path, .. }
                if label == "transcript.md" && path == "01-plan/transcript.md"
        )
    });

    let buffer = render_to_buffer(&mut app, 140, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Codex / Astra 6.3 / High ",
        Some("1.2M in · 25.1k out"),
    );
    let row = buffer_row_text(&buffer, panel.y, panel.x, panel.width);
    assert!(row.contains("1.2M in · 25.1k out"), "{row:?}");
    assert!(!row.contains("cached"), "{row:?}");
    assert!(!row.contains("tokens"), "{row:?}");

    let buffer = render_to_buffer(&mut app, 120, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Astra 6.3 / High ",
        Some("1.2M tokens"),
    );
    let row = buffer_row_text(&buffer, panel.y, panel.x, panel.width);
    assert!(!row.contains("Codex"), "{row:?}");

    let buffer = render_to_buffer(&mut app, 80, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Astra 6.3 ",
        Some("1.2M tokens"),
    );
    let row = buffer_row_text(&buffer, panel.y, panel.x, panel.width);
    assert!(!row.contains("Codex"), "{row:?}");
    assert!(!row.contains("/ High"), "{row:?}");

    let buffer = render_to_buffer(&mut app, 51, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_eq!(panel.width, 46);
    let model_col = assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Astra… ",
        Some("1.2M tokens"),
    );
    let row = buffer_row_text(&buffer, panel.y, panel.x, panel.width);
    assert!(!row.contains("Astra 6.3"), "{row:?}");
    let body = (panel.y + 1..panel.y + panel.height - 1)
        .map(|y| buffer_row_text(&buffer, y, panel.x + 1, panel.width.saturating_sub(2)))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!body.contains("Astra…"), "{body}");
    assert!(!body.contains("Codex"), "{body}");
    assert!(model_col > 0);

    let buffer = render_to_buffer(&mut app, 50, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_eq!(panel.width, 45);
    let row = buffer_row_text(&buffer, panel.y, panel.x, panel.width);
    assert!(row.contains("1.2M tokens"), "{row:?}");
    assert!(!row.contains("Astra"), "{row:?}");
    assert!(!row.contains('…'), "{row:?}");
    let body = (panel.y + 1..panel.y + panel.height - 1)
        .map(|y| buffer_row_text(&buffer, y, panel.x + 1, panel.width.saturating_sub(2)))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!body.contains("Astra"), "{body}");

    app.icon_mode = IconMode::Ascii;
    let buffer = render_to_buffer(&mut app, 51, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Ast... ",
        Some("1.2M tokens"),
    );
}

fn prepare_background_transcript_tab(
    root: &Utf8Path,
    run: RecentTask,
    transcript_path: &str,
) -> (TuiApp, mpsc::UnboundedReceiver<TuiMessage>, u64) {
    let task_id = run.metadata.id;
    let mut app = test_app(root.to_path_buf());
    app.recent_tasks = vec![run];
    seed_transcript_usage(
        &mut app,
        task_id,
        transcript_path,
        transcript_header_tokens(),
    );
    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);
    let (app_tx, mut rx) = mpsc::unbounded_channel();
    app.runtime_tx = Some(app_tx);
    if let Some(tab) = app.tab_mut_by_id(tab_id)
        && let MainTabKind::Task(run) = &mut tab.kind
    {
        run.output.expanded_folders.insert("exec:1".to_owned());
        run.output.focus = TaskOutputFocus::Content;
        run.output.selected_key = Some(TaskOutputSelectionKey::File {
            path: transcript_path.to_owned(),
        });
    }
    app.task_output_entries_cache.remove(&tab_id);
    let _ = app.task_output_state_for_tab(tab_id);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "artifact entries did not load");
        match rx.try_recv() {
            Ok(TuiMessage::ArtifactEntries(tab, cache)) if tab == tab_id => {
                app.publish_entries(tab, *cache);
                break;
            }
            Ok(_) | Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                panic!("artifact entries channel closed");
            }
        }
    }
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    assert!(
        matches!(
            state.entries.get(state.selected_output),
            Some(TaskOutputEntry::File { label, path, .. })
                if label == "transcript.md" && path == transcript_path
        ) || matches!(
            state.entries.get(state.selected_output),
            Some(TaskOutputEntry::LiveTranscript { path: Some(path), .. })
                if path == transcript_path
        ),
        "selected entry: {:?}",
        state.entries.get(state.selected_output)
    );
    (app, rx, tab_id)
}

#[test]
fn artifacts_transcript_header_repaint_does_no_io() {
    let (_temp, root) = temp_root();
    let completed = transcript_header_task(
        &root,
        "test",
        "plan",
        false,
        1,
        &[("gpt-6.3-astra", "high")],
    );
    let (mut app, _rx, tab_id) =
        prepare_background_transcript_tab(&root, completed, "01-plan/transcript.md");
    let _guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 160, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Codex / Astra 6.3 / High ",
        Some("1.2M in · 25.1k out · 60.0k cached"),
    );
    let buffer = render_to_buffer(&mut app, 160, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "plan/transcript.md",
        " Codex / Astra 6.3 / High ",
        Some("1.2M in · 25.1k out · 60.0k cached"),
    );
    drop(_guard);

    let live_run =
        transcript_header_task(&root, "test", "plan", true, 1, &[("gpt-6.3-astra", "high")]);
    let (mut app, _rx, tab_id) =
        prepare_background_transcript_tab(&root, live_run, "01-plan/transcript.md");
    let _guard = crate::tui::guarded_fs::forbid_io();
    let buffer = render_to_buffer(&mut app, 160, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "Transcript",
        " Codex / Astra 6.3 / High ",
        Some("1.2M in · 25.1k out · 60.0k cached"),
    );
    let buffer = render_to_buffer(&mut app, 160, 30);
    let panel = task_output_panel_rect(&app, tab_id);
    assert_centered_model_header(
        &app,
        &buffer,
        panel,
        tab_id,
        "Transcript",
        " Codex / Astra 6.3 / High ",
        Some("1.2M in · 25.1k out · 60.0k cached"),
    );
}

#[test]
fn transcript_header_usage_and_model_balancing_steps_down_semantically() {
    use crate::tui::projections::TranscriptUsage;
    use crate::tui::task_cost::UsageCostResult;
    let usage = TranscriptUsage {
        tokens: transcript_header_tokens(),
        cost: UsageCostResult::default(),
    };
    let candidates = vec![
        "Codex / Astra 6.3 / High".to_owned(),
        "Astra 6.3 / High".to_owned(),
        "Astra 6.3".to_owned(),
    ];
    let title_width = UnicodeWidthStr::width("plan/transcript.md");
    let (usage_text, model) = select_task_output_header_usage_and_model(
        90,
        title_width,
        false,
        Some(&usage),
        &candidates,
    );
    assert_eq!(
        usage_text.as_deref(),
        Some("1.2M in · 25.1k out · 60.0k cached")
    );
    assert_eq!(model.as_deref(), Some("Codex / Astra 6.3 / High"));

    let (usage_text, model) = select_task_output_header_usage_and_model(
        80,
        title_width,
        false,
        Some(&usage),
        &candidates,
    );
    assert_eq!(usage_text.as_deref(), Some("1.2M in · 25.1k out"));
    assert_eq!(model.as_deref(), Some("Codex / Astra 6.3 / High"));

    let (usage_text, model) = select_task_output_header_usage_and_model(
        70,
        title_width,
        false,
        Some(&usage),
        &candidates,
    );
    assert_eq!(usage_text.as_deref(), Some("1.2M tokens"));
    assert_eq!(model.as_deref(), Some("Codex / Astra 6.3 / High"));

    let (usage_text, model) = select_task_output_header_usage_and_model(
        62,
        title_width,
        false,
        Some(&usage),
        &candidates,
    );
    assert_eq!(usage_text.as_deref(), Some("1.2M tokens"));
    assert_eq!(model.as_deref(), Some("Astra 6.3 / High"));

    let (usage_text, model) = select_task_output_header_usage_and_model(
        55,
        title_width,
        false,
        Some(&usage),
        &candidates,
    );
    assert_eq!(usage_text.as_deref(), Some("1.2M tokens"));
    assert_eq!(model.as_deref(), Some("Astra 6.3"));

    let (usage_text, model) = select_task_output_header_usage_and_model(
        47,
        title_width,
        false,
        Some(&usage),
        &candidates,
    );
    assert_eq!(usage_text.as_deref(), Some("1.2M in · 25.1k out"));
    assert_eq!(model, None);
}

#[test]
fn transcript_header_fit_truncates_to_minimum_width_and_hides_cleanly() {
    let candidates = vec![
        "Codex / Astra 6.3 / High".to_owned(),
        "Astra 6.3 / High".to_owned(),
        "Astra 6.3".to_owned(),
    ];
    assert_eq!(
        fit_centered_model_header(&candidates, 24, IconMode::Unicode).as_deref(),
        Some("Codex / Astra 6.3 / High")
    );
    assert_eq!(
        fit_centered_model_header(&candidates, 23, IconMode::Unicode).as_deref(),
        Some("Astra 6.3 / High")
    );
    assert_eq!(
        fit_centered_model_header(&candidates, 15, IconMode::Unicode).as_deref(),
        Some("Astra 6.3")
    );
    assert_eq!(
        fit_centered_model_header(&candidates, 8, IconMode::Unicode).as_deref(),
        Some("Astra 6…")
    );
    assert_eq!(
        fit_centered_model_header(&candidates, 6, IconMode::Unicode).as_deref(),
        Some("Astra…")
    );
    assert_eq!(
        fit_centered_model_header(&candidates, 8, IconMode::Ascii).as_deref(),
        Some("Astra...")
    );
    assert_eq!(
        fit_centered_model_header(&candidates, 6, IconMode::Ascii).as_deref(),
        Some("Ast...")
    );
    assert_eq!(
        fit_centered_model_header(&candidates, 5, IconMode::Unicode),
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

struct SteerableFixture {
    task_key: TaskKey,
    task_id: uuid::Uuid,
    turn: crate::workflow_steering::Turn,
    _events: mpsc::UnboundedReceiver<crate::harness_adapters::HarnessStreamEvent>,
}

impl SteerableFixture {
    fn seed_receipt(&mut self, app: &mut TuiApp, text: &str, status: crate::acp::Delivery) {
        let endpoint = app
            .active_tasks
            .get(&self.task_key)
            .expect("active task")
            .steering
            .as_ref()
            .expect("steering subscription")
            .borrow()
            .clone()
            .expect("published steering endpoint");
        let receipt = endpoint.text(text);
        let submitted = self
            .turn
            .try_recv()
            .expect("provider turn accepts the steering submission");
        self.turn.finish(submitted.id, status);
        app.workflow_steering.push_receipt_for_test(receipt);
    }
}

fn steerable_app(root: &Utf8Path, run: RecentTask) -> (TuiApp, SteerableFixture) {
    let task_id = run.metadata.id;
    let task_dir = run.task_dir.clone();
    let mut app = test_app(root.to_path_buf());
    app.recent_tasks = vec![run];
    let task_key = app.allocate_task_key();
    let mut active = ActiveTask::queued(
        task_id,
        task_dir,
        "test".to_owned(),
        Some("steerable task".to_owned()),
        None,
        HarnessTerminalSize::default(),
        true,
    );
    active.phase = crate::tui::scheduler::ActiveTaskPhase::Running;
    active.append_semantic_transcript_event(
        "ask",
        TranscriptEvent::agent("visible prompt\n".to_owned()),
    );
    let mut request = crate::workflow_steering::test_request(root, HarnessKind::Codex);
    let (subscription, events) = crate::workflow_steering::fixture(&mut request, task_id, root);
    let turn = crate::workflow_steering::Turn::open(&request, "session", "turn-1", None, true)
        .expect("steering turn opens");
    active.steering = Some(subscription);
    app.active_tasks.insert(task_key, active);
    (
        app,
        SteerableFixture {
            task_key,
            task_id,
            turn,
            _events: events,
        },
    )
}

fn steering_hit(
    app: &TuiApp,
    tab_id: u64,
    matches_action: impl Fn(SteeringAction) -> bool,
) -> Option<TaskOutputActionHit> {
    app.layout
        .task_output_action_hits
        .iter()
        .find(|hit| {
            hit.tab_id == tab_id
                && match hit.action {
                    TaskOutputAction::Steering(action) => matches_action(action),
                    _ => false,
                }
        })
        .copied()
}

fn active_tab_id(app: &TuiApp) -> u64 {
    app.tabs[app.active_tab].id
}

const STEERING_COMPOSER_HINT: &str = "Type a steering prompt to guide this step";
const NORMAL_COMPOSER_HINT: &str = "Ask Forgra to work on this repository";

fn steering_prompt_rect(app: &TuiApp, tab_id: u64) -> Rect {
    steering_hit(app, tab_id, |action| action == SteeringAction::Prompt)
        .expect("steering prompt hit is rendered")
        .area
}

fn assert_rect_bg(buffer: &Buffer, area: Rect, bg: Color) {
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let cell = &buffer[(x, y)];
            assert_eq!(
                cell.bg, bg,
                "cell ({x}, {y}) in {area:?} has bg {:?}, expected {bg:?}",
                cell.bg
            );
        }
    }
}

fn assert_shaded_prompt(buffer: &Buffer, app: &TuiApp, prompt: Rect, expected_height: u16) {
    assert_eq!(prompt.height, expected_height, "prompt area: {prompt:?}");
    assert_rect_bg(buffer, prompt, app.palette.composer_bg);
}

fn open_steering_editor_by_click(
    app: &mut TuiApp,
    tab_id: u64,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
) {
    let _ = render_to_text(app, 140, 40);
    let steer = steering_hit(app, tab_id, |action| {
        matches!(action, SteeringAction::Open(_))
    })
    .expect("Steer hit is rendered");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            steer.area.x,
            steer.area.y,
        ),
        app_tx,
        log_tx,
    )
    .unwrap();
}

fn press_steering_key(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    code: KeyCode,
    modifiers: KeyModifiers,
) {
    app.handle_key(KeyEvent::new(code, modifiers), app_tx, log_tx)
        .unwrap();
}

fn type_steering_text(
    app: &mut TuiApp,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<crate::task_runner::TaskEvent>,
    text: &str,
) {
    for ch in text.chars() {
        press_steering_key(app, app_tx, log_tx, KeyCode::Char(ch), KeyModifiers::NONE);
    }
}

#[test]
fn steerable_composer_renders_three_shaded_rows_and_hint() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let (app_tx, log_tx) = test_channels();
    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);

    open_steering_editor_by_click(&mut app, tab_id, &app_tx, &log_tx);
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);

    let divider_y = prompt.y.checked_sub(1).expect("divider row above prompt");
    let divider = buffer_row_text(&buffer, divider_y, prompt.x, prompt.width);
    let rule = if app.icon_mode == IconMode::Ascii {
        '-'
    } else {
        '─'
    };
    assert!(
        divider.chars().all(|ch| ch == rule),
        "divider row: {divider:?}"
    );
    let middle = buffer_row_text(&buffer, prompt.y + 1, prompt.x, prompt.width);
    assert!(
        middle.contains(STEERING_COMPOSER_HINT),
        "middle row: {middle:?}"
    );
    assert!(
        !buffer_to_text(&buffer).contains(NORMAL_COMPOSER_HINT),
        "steering editor must replace the generic hint"
    );

    app.workflow_steering.dismiss(tab_id);
    let _ = render_to_buffer(&mut app, 140, 40);
    press_steering_key(
        &mut app,
        &app_tx,
        &log_tx,
        KeyCode::Char('S'),
        KeyModifiers::SHIFT,
    );
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    let middle = buffer_row_text(&buffer, prompt.y + 1, prompt.x, prompt.width);
    assert!(
        middle.contains(STEERING_COMPOSER_HINT),
        "middle row: {middle:?}"
    );
    assert!(
        !buffer_to_text(&buffer).contains(NORMAL_COMPOSER_HINT),
        "Shift+S steering editor must replace the generic hint"
    );

    app.open_core_tab(MainView::Dashboard);
    let dashboard = render_to_text(&mut app, 140, 40);
    assert!(
        dashboard.contains(NORMAL_COMPOSER_HINT),
        "dashboard composer keeps the generic hint: {dashboard}"
    );
}

#[test]
fn steerable_composer_multiline_grows_and_short_pane_clamps() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let (app_tx, log_tx) = test_channels();
    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);

    open_steering_editor_by_click(&mut app, tab_id, &app_tx, &log_tx);
    let buffer = render_to_buffer(&mut app, 140, 40);
    assert_shaded_prompt(&buffer, &app, steering_prompt_rect(&app, tab_id), 3);

    type_steering_text(&mut app, &app_tx, &log_tx, "one");
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    assert!(
        buffer_row_text(&buffer, prompt.y + 1, prompt.x, prompt.width).contains("one"),
        "single-line input is centered in the 3-row box"
    );

    press_steering_key(
        &mut app,
        &app_tx,
        &log_tx,
        KeyCode::Enter,
        KeyModifiers::SHIFT,
    );
    type_steering_text(&mut app, &app_tx, &log_tx, "two");
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    assert!(buffer_row_text(&buffer, prompt.y, prompt.x, prompt.width).contains("one"));
    assert!(buffer_row_text(&buffer, prompt.y + 1, prompt.x, prompt.width).contains("two"));
    assert!(
        buffer_row_text(&buffer, prompt.y + 2, prompt.x, prompt.width)
            .chars()
            .all(|ch| ch == ' '),
        "blank trailing row stays empty but shaded"
    );

    press_steering_key(
        &mut app,
        &app_tx,
        &log_tx,
        KeyCode::Enter,
        KeyModifiers::SHIFT,
    );
    type_steering_text(&mut app, &app_tx, &log_tx, "three");
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    assert!(buffer_row_text(&buffer, prompt.y + 2, prompt.x, prompt.width).contains("three"));

    press_steering_key(
        &mut app,
        &app_tx,
        &log_tx,
        KeyCode::Enter,
        KeyModifiers::SHIFT,
    );
    type_steering_text(&mut app, &app_tx, &log_tx, "four");
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 4);
    assert!(buffer_row_text(&buffer, prompt.y, prompt.x, prompt.width).contains("one"));
    assert!(buffer_row_text(&buffer, prompt.y + 3, prompt.x, prompt.width).contains("four"));

    let short = render_to_buffer(&mut app, 140, 9);
    let short_prompt = steering_prompt_rect(&app, tab_id);
    assert!(
        short_prompt.height < 3,
        "short pane clamps the expanded steering box: {short_prompt:?}"
    );
    assert_rect_bg(&short, short_prompt, app.palette.composer_bg);

    let _ = render_to_buffer(&mut app, 140, 6);
}

#[test]
fn steerable_composer_hides_hint_on_turn_end_and_shades_copy_chips() {
    let (_temp, root) = temp_root();
    let (mut app, mut fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let (app_tx, log_tx) = test_channels();
    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);

    open_steering_editor_by_click(&mut app, tab_id, &app_tx, &log_tx);
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    assert!(
        buffer_row_text(&buffer, prompt.y + 1, prompt.x, prompt.width)
            .contains(STEERING_COMPOSER_HINT)
    );

    fixture.turn.pause(true);
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    let notice = buffer_row_text(&buffer, prompt.y - 1, prompt.x, prompt.width);
    assert!(
        notice.contains("Waiting for a question or approval"),
        "{notice:?}"
    );
    let middle = buffer_row_text(&buffer, prompt.y + 1, prompt.x, prompt.width);
    assert!(
        middle.contains(STEERING_COMPOSER_HINT),
        "paused draft remains writable: {middle:?}"
    );

    fixture.turn.close_input();
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    let notice = buffer_row_text(&buffer, prompt.y - 1, prompt.x, prompt.width);
    assert!(notice.contains("Turn ended · Ctrl+C copy"), "{notice:?}");
    assert!(
        !buffer_to_text(&buffer).contains(STEERING_COMPOSER_HINT),
        "ended empty steering draft hides the hint"
    );

    app.workflow_steering.attach_image_for_test(
        tab_id,
        crate::workflows::types::PngAttachment {
            name: "image.png".to_owned(),
            width: 1,
            height: 1,
            size_bytes: 4,
            png_bytes: vec![1, 2, 3, 4],
        },
    );
    let buffer = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&buffer, &app, prompt, 3);
    let notice = buffer_row_text(&buffer, prompt.y - 1, prompt.x, prompt.width);
    assert!(notice.contains("Turn ended · Ctrl+C copy"), "{notice:?}");
    let chips_y = prompt.bottom();
    assert_rect_bg(
        &buffer,
        Rect::new(prompt.x, chips_y, prompt.width, 1),
        app.palette.composer_bg,
    );
    let chips = buffer_row_text(&buffer, chips_y, prompt.x, prompt.width);
    assert!(chips.contains("[Copy 1]"), "chips row: {chips:?}");
    let copy = steering_hit(&app, tab_id, |action| action == SteeringAction::Image(0))
        .expect("Copy 1 image hit is rendered");
    assert_eq!(copy.area.y, chips_y);
}

#[test]
fn steerable_composer_repaint_and_typing_do_no_io() {
    let (_temp, root) = temp_root();
    let (mut app, mut fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let (app_tx, _app_rx) = mpsc::unbounded_channel();
    let (log_tx, _log_rx) = mpsc::unbounded_channel();
    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);
    let generation = {
        let active = app
            .active_tasks
            .get(&fixture.task_key)
            .expect("active task");
        active
            .steering
            .as_ref()
            .expect("steering subscription")
            .borrow()
            .clone()
            .expect("published steering endpoint")
            .target
            .generation
    };
    app.steering_action(tab_id, SteeringAction::Open(generation), 0, 0);
    assert!(
        app.steering_caret().is_some(),
        "steering editor opens before the guard"
    );
    app.runtime_tx = Some(app_tx.clone());

    let guard = crate::tui::guarded_fs::forbid_io();

    let cold = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&cold, &app, prompt, 3);
    let middle = buffer_row_text(&cold, prompt.y + 1, prompt.x, prompt.width);
    assert!(middle.contains(STEERING_COMPOSER_HINT), "{middle:?}");

    let warm = render_to_buffer(&mut app, 140, 40);
    let warm_prompt = steering_prompt_rect(&app, tab_id);
    let middle = buffer_row_text(&warm, warm_prompt.y + 1, warm_prompt.x, warm_prompt.width);
    assert!(middle.contains(STEERING_COMPOSER_HINT), "{middle:?}");

    press_steering_key(
        &mut app,
        &app_tx,
        &log_tx,
        KeyCode::Char('x'),
        KeyModifiers::NONE,
    );
    let typed = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    let row = buffer_row_text(&typed, prompt.y + 1, prompt.x, prompt.width);
    assert!(row.contains('x'), "typed character renders: {row:?}");

    press_steering_key(
        &mut app,
        &app_tx,
        &log_tx,
        KeyCode::Backspace,
        KeyModifiers::NONE,
    );
    let cleared = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    let middle = buffer_row_text(&cleared, prompt.y + 1, prompt.x, prompt.width);
    assert!(middle.contains(STEERING_COMPOSER_HINT), "{middle:?}");

    fixture.turn.close_input();
    let ended = render_to_buffer(&mut app, 140, 40);
    let prompt = steering_prompt_rect(&app, tab_id);
    assert_shaded_prompt(&ended, &app, prompt, 3);
    let middle = buffer_row_text(&ended, prompt.y + 1, prompt.x, prompt.width);
    assert!(!middle.contains(STEERING_COMPOSER_HINT), "{middle:?}");
    let notice = buffer_row_text(&ended, prompt.y - 1, prompt.x, prompt.width);
    assert!(notice.contains("Turn ended · Ctrl+C copy"), "{notice:?}");

    drop(guard);
}

#[test]
fn steerable_task_tab_resolves_active_key_and_renders_steer() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    assert!(
        !app.tabs
            .iter()
            .any(|tab| matches!(tab.kind, MainTabKind::ActiveTask(_))),
        "fixture simulates a diagram launch with no ActiveTask tab"
    );

    app.open_task_tab(fixture.task_id);

    assert!(matches!(
        active_tab_kind(&app),
        Some(MainTabKind::Task(run)) if run.task_id == fixture.task_id
    ));
    let tab_id = active_tab_id(&app);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state");
    assert_eq!(
        state.active_task_key, None,
        "Task tabs keep previewing transcript.md instead of the live buffer"
    );
    assert_eq!(state.steering_task_key, Some(fixture.task_key));
    assert!(matches!(
        state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { .. }
    ));

    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_some(),
        "rendered live transcript exposes Steer"
    );
}

#[test]
fn steerable_task_tab_previews_saved_transcript_without_live_scroll_state() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));

    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);
    let text = render_to_text(&mut app, 120, 40);

    assert!(
        text.contains("saved transcript"),
        "Task tab renders transcript.md, which keeps following the file: {text}"
    );
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_some(),
        "Steer stays available on the file preview"
    );
    app.scroll_task_transcript_by_id(tab_id, -1, 3);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        !app.transcript_fold_states.contains_key(&tab_id),
        "Task tabs never share the active task's live history paging"
    );
}

#[test]
fn reusing_active_task_tab_without_sequence_preserves_selection_lock_and_scroll() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 2));
    let tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: Some(fixture.task_key),
        workflow_id: "test".to_owned(),
        task_id: Some(fixture.task_id),
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: true,
        follow_tail: false,
    }));
    if let Some(tab) = app.tabs.iter_mut().find(|tab| tab.id == tab_id)
        && let MainTabKind::ActiveTask(run) = &mut tab.kind
    {
        run.output.expanded_folders.insert("exec:1".to_owned());
        run.output.content_scroll = 9;
        run.output.transcript_scroll = 4;
    }

    app.open_task_execution_output(fixture.task_id, None);

    assert_eq!(active_tab_id(&app), tab_id);
    let tab = app
        .tabs
        .iter()
        .find(|tab| tab.id == tab_id)
        .expect("active tab");
    let MainTabKind::ActiveTask(run) = &tab.kind else {
        panic!("tab stays an ActiveTask tab");
    };
    assert!(
        run.output_selection_locked,
        "reusing an already-open tab with sequence=None preserves selection lock"
    );
    assert!(run.output.expanded_folders.contains("exec:1"));
    assert_eq!(run.output.content_scroll, 9);
    assert_eq!(run.output.transcript_scroll, 4);
    assert!(!run.follow_tail);
}

#[test]
fn steerable_dashboard_task_tab_supports_key_click_and_recovery() {
    let (_temp, root) = temp_root();
    let (mut app, mut fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let (app_tx, log_tx) = test_channels();

    let tab_id = app
        .open_dashboard_task_output_tab(fixture.task_id)
        .expect("dashboard task tab opens");
    let _ = render_to_text(&mut app, 120, 40);
    let _steer = steering_hit(&app, tab_id, |action| {
        matches!(action, SteeringAction::Open(_))
    })
    .expect("Steer hit is rendered");

    app.handle_key(
        KeyEvent::new(KeyCode::Char('S'), KeyModifiers::SHIFT),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Send).is_some(),
        "S shortcut opens the steering editor"
    );
    app.workflow_steering.dismiss(tab_id);

    let _ = render_to_text(&mut app, 120, 40);
    let steer = steering_hit(&app, tab_id, |action| {
        matches!(action, SteeringAction::Open(_))
    })
    .expect("Steer hit is rendered again after dismissing the editor");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            steer.area.x,
            steer.area.y,
        ),
        &app_tx,
        &log_tx,
    )
    .unwrap();
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Send).is_some(),
        "clicking Steer opens the steering editor"
    );
    app.workflow_steering.dismiss(tab_id);

    fixture.seed_receipt(&mut app, "correction", crate::acp::Delivery::NotSent);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Recover).is_some(),
        "recoverable receipt exposes Recover"
    );
    app.handle_key(ctrl_key('r'), &app_tx, &log_tx).unwrap();
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| action == SteeringAction::Restore).is_some(),
        "Ctrl+R opens steering recovery"
    );
}

#[test]
fn steerable_task_tab_loses_steering_when_active_task_removed() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));

    app.open_task_tab(fixture.task_id);
    let tab_id = active_tab_id(&app);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_some()
    );

    app.active_tasks.remove(&fixture.task_key);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("task output state after removal");
    assert_eq!(state.active_task_key, None);
    assert_eq!(state.steering_task_key, None);
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_none(),
        "removed active task renders no Steer hit"
    );
}

#[test]
fn completed_task_tab_keeps_static_transcript_without_steering() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let run = write_steerable_task(&root, false, 1);
    let task_id = run.metadata.id;
    app.recent_tasks = vec![run];

    app.open_task_tab(task_id);
    let tab_id = active_tab_id(&app);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("completed task output state");
    assert_eq!(state.active_task_key, None);
    assert_eq!(state.steering_task_key, None);
    assert!(matches!(
        &state.entries[state.selected_output],
        TaskOutputEntry::File { label, .. } if label.as_str() == "transcript.md"
    ));
    let _ = render_to_text(&mut app, 120, 40);
    assert!(
        steering_hit(&app, tab_id, |action| matches!(
            action,
            SteeringAction::Open(_)
        ))
        .is_none(),
        "completed task renders no Steer hit"
    );
}

#[test]
fn dashboard_output_reuses_existing_active_task_tab() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 1));
    let tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: Some(fixture.task_key),
        workflow_id: "test".to_owned(),
        task_id: Some(fixture.task_id),
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: false,
        follow_tail: true,
    }));
    if let Some(active) = app.active_tasks.get_mut(&fixture.task_key) {
        active.tab_id = Some(tab_id);
    }
    let tabs_before = app.tabs.len();

    let returned = app.open_dashboard_task_output_tab(fixture.task_id);

    assert_eq!(returned, Some(tab_id));
    assert_eq!(active_tab_id(&app), tab_id);
    assert_eq!(
        app.tabs.len(),
        tabs_before,
        "no duplicate Task tab is added"
    );
    assert!(
        !app.tabs.iter().any(
            |tab| matches!(&tab.kind, MainTabKind::Task(run) if run.task_id == fixture.task_id)
        )
    );
}

#[test]
fn step_output_targeting_locks_selection_on_reused_active_task_tab() {
    let (_temp, root) = temp_root();
    let (mut app, fixture) = steerable_app(&root, write_steerable_task(&root, true, 2));
    let tab_id = app.push_tab(MainTabKind::ActiveTask(ActiveTaskTab {
        task_key: Some(fixture.task_key),
        workflow_id: "test".to_owned(),
        task_id: Some(fixture.task_id),
        selected_step: 0,
        output: TaskOutputViewState::active_default(),
        output_selection_locked: false,
        follow_tail: true,
    }));
    if let Some(tab) = app.tabs.iter_mut().find(|tab| tab.id == tab_id)
        && let MainTabKind::ActiveTask(run) = &mut tab.kind
    {
        run.output.selected = 0;
        run.output.content_scroll = 5;
    }

    app.open_task_execution_output(fixture.task_id, Some(1));

    assert_eq!(active_tab_id(&app), tab_id);
    {
        let tab = app
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .expect("active tab");
        let MainTabKind::ActiveTask(run) = &tab.kind else {
            panic!("tab stays an ActiveTask tab");
        };
        assert!(
            run.output_selection_locked,
            "execution targeting locks selection"
        );
        assert!(run.output.expanded_folders.contains("exec:1"));
        assert_eq!(
            run.output.content_scroll, 0,
            "selection change resets scroll"
        );
    }
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state after execution targeting");
    assert!(state.expanded_steps.contains("exec:1"));
    assert!(matches!(
        &state.entries[state.selected_output],
        TaskOutputEntry::File { label, path, .. }
            if label.as_str() == "transcript.md" && path.as_str() == "01-ask/transcript.md"
    ));

    let selected_before = state.selected_output;
    let returned = app.open_dashboard_task_output_tab(fixture.task_id);
    assert_eq!(
        returned,
        Some(tab_id),
        "plain dashboard open reuses the tab"
    );
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state after plain reuse");
    assert_eq!(state.selected_output, selected_before);
    assert!(state.expanded_steps.contains("exec:1"));

    app.open_dashboard_task_step_output_tab(fixture.task_id, "ask");
    {
        let tab = app
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .expect("active tab");
        let MainTabKind::ActiveTask(run) = &tab.kind else {
            panic!("tab stays an ActiveTask tab");
        };
        assert!(run.output_selection_locked);
        assert!(run.output.expanded_folders.contains("exec:2"));
    }
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state after step targeting");
    assert!(state.expanded_steps.contains("exec:2"));
    assert!(matches!(
        &state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { step_id, path }
            if step_id.as_str() == "ask"
                && path.as_deref() == Some("02-ask/transcript.md")
    ));
    let _ = render_to_text(&mut app, 120, 40);
    let state = app
        .task_output_state_for_tab(tab_id)
        .expect("state survives render");
    assert!(matches!(
        state.entries[state.selected_output],
        TaskOutputEntry::LiveTranscript { .. }
    ));
}

#[test]
fn artifact_preview_expands_tabs_and_preserves_workflow_offsets() {
    let _guard = crate::tui::guarded_fs::forbid_io();
    let path = Utf8PathBuf::from("sample.cpp");
    let lines = vec![
        "\tif (ready) {".to_owned(),
        "\t\tvalue\t=\t42;".to_owned(),
        "}".to_owned(),
    ];
    let text = highlighted_file_text_without_line_numbers(&path, &lines, ThemePalette::dark());
    let mut positions = WorkflowRows {
        blocks: vec![(0, FoldId::Call(0))],
        ..Default::default()
    };
    let (wrapped, _) = wrap_calls(&text, &[], &[], 16, &mut [], &mut [], &mut positions);

    assert_eq!(positions.offsets, vec![0, 14, 22, 28]);
    let rendered = wrapped
        .lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    assert_eq!(
        rendered,
        ["    if (ready) {", "        value", "        =   42;", "}"]
    );
    assert!(!rendered.iter().any(|line| line.contains('\t')));
    let (plain, _) = wrap_artifact_preview(&text, &[], &[], 16);
    let plain_lines = plain
        .lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    assert_eq!(
        plain_lines, rendered,
        "soft_wrap_line and soft_wrap_with_offsets should render tabs identically"
    );

    let backend = TestBackend::new(16, 5);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            frame.render_widget(
                ratatui::widgets::Paragraph::new(wrapped.clone()),
                Rect {
                    x: 0,
                    y: 0,
                    width: 16,
                    height: 5,
                },
            );
        })
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    assert_eq!(buffer_row_text(&buffer, 0, 0, 16), "    if (ready) {");
    assert!(buffer_row_text(&buffer, 1, 0, 16).starts_with("        value"));
    assert!(buffer_row_text(&buffer, 2, 0, 16).starts_with("        =   42;"));
    for y in 0_u16..4 {
        for x in 0_u16..16 {
            assert_ne!(buffer[(x, y)].symbol(), "\t");
        }
    }
    assert!(
        (0_u16..16).any(|x| buffer[(x, 0)].fg != Color::Reset),
        "tab-indented tokens should keep syntax colors"
    );
}

#[test]
fn task_output_lists_labeling_transcript_after_classification_with_status_notice() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let mut run = transcript_header_task(&root, "plan_implement_review", "plan", false, 1, &[]);
    let exec = &mut run.metadata.step_executions[0];
    exec.transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::labeling(3),
        status: TranscriptStatus::TimedOut,
    });
    let dir = run.task_dir.join(&exec.execution_dir);
    fs::write(dir.join("labeling.md"), "# Labeling\n\nLABELING BODY\n").unwrap();
    let expanded = BTreeSet::from([format!("exec:{}", exec.sequence)]);
    let entries = crate::tui::task_output_entries(&run, &expanded);
    let file_labels: Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            TaskOutputEntry::File { label, .. } => Some(label.as_str()),
            _ => None,
        })
        .collect();
    let explain_idx = file_labels
        .iter()
        .position(|label| *label == "Explain 01")
        .expect("explain entry");
    let class_idx = file_labels
        .iter()
        .position(|label| *label == "classification-transcript.md")
        .expect("classification entry");
    let label_idx = file_labels
        .iter()
        .position(|label| *label == "labeling.md (timed out)")
        .expect("labeling entry");
    assert!(
        explain_idx < class_idx && class_idx < label_idx,
        "{file_labels:?}"
    );
}

#[tokio::test]
async fn task_tab_large_transcript_evicted_by_retain_layouts_preserves_scroll_and_anchor() {
    let (_temp, root) = temp_root();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = test_app(root.clone());
    app.runtime_tx = Some(tx.clone());

    // Build a task with BOTH:
    // 1. A large plain workflow transcript (> INLINE = 256 KiB) that uses the layout worker and
    //    is tracked/evicted by retain_layouts();
    // 2. An indexed workflow transcript with a fold anchor so we also verify placeholder frames
    //    never clobber view.folds.anchor or view.scroll.
    let mut run = transcript_header_task(&root, "plan_implement_review", "plan", false, 1, &[]);
    let task_id = run.metadata.id;
    let exec_dir = run
        .task_dir
        .join(&run.metadata.step_executions[0].execution_dir);
    let large_transcript_path = exec_dir.join("transcript.md");
    let mut plain_body = String::new();
    for i in 1..=320 {
        plain_body.push_str(&format!("LARGE_WF_LINE_{i:03} {}\n", "w".repeat(900)));
    }
    fs::write(&large_transcript_path, &plain_body).unwrap();
    run.metadata.status = TaskStatus::Completed;
    let store = ArtifactStore::open(&root, task_id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    app.recent_tasks = vec![run.clone()];

    // Open the Task tab and wait for TranscriptLoaded + layout worker to finish.
    let tab_id = app
        .open_dashboard_task_output_tab(task_id)
        .expect("task output tab");
    if let Some(MainTab {
        kind: MainTabKind::Task(task_tab),
        ..
    }) = app.tab_mut_by_id(tab_id)
    {
        task_tab.output.expanded_folders.insert("exec:1".to_owned());
        task_tab.output.selected_key = Some(TaskOutputSelectionKey::File {
            path: "01-plan/transcript.md".to_owned(),
        });
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let _ = render_to_buffer(&mut app, 120, 30);
        while let Ok(msg) = rx.try_recv() {
            app.handle_tui_message_with_sender(msg, &tx);
        }
        let ready = app
            .task_artifact_preview_cache
            .get(&tab_id)
            .is_some_and(|cache| {
                cache.key.path == large_transcript_path
                    && !matches!(cache.key.file, FileSignature::Session(0))
                    && cache.line_count > 50
            })
            && !app
                .artifact_jobs
                .get(&tab_id)
                .is_some_and(|job| job.loading);
        if ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out loading large transcript"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Scroll up into the middle of the large workflow transcript and record it in layout_recency.
    app.scroll_task_output_content_by_id(tab_id, -1, 30);
    let before_buffer = render_to_buffer(&mut app, 120, 30);
    app.retain_layouts();
    assert!(app.artifact_jobs.contains_key(&tab_id));
    let saved_scroll = match &app.tab_by_id(tab_id).unwrap().kind {
        MainTabKind::Task(task_tab) => task_tab.output.content_scroll,
        _ => unreachable!(),
    };
    assert!(saved_scroll > 0);
    let test_anchor = (FoldId::Call(42), 3);
    app.task_artifact_views
        .entry(tab_id)
        .or_default()
        .entry(large_transcript_path.clone())
        .or_default()
        .folds
        .anchor = Some(test_anchor);
    let content_area = app
        .task_artifact_preview_area_for_tab(tab_id)
        .expect("content area");
    let expected_top_row = buffer_row_text(
        &before_buffer,
        content_area.y,
        content_area.x,
        content_area.width,
    );

    // Open 3 large file tabs and render each with retain_layouts() so `tab_id` gets evicted!
    for i in 0..3 {
        let path = root.join(format!("large-{i}.txt"));
        fs::write(&path, "filler line\n".repeat(40_000)).unwrap();
        let file_tab = read_only_file_tab(&root, path, 0, 0);
        assert!(matches!(file_tab.content, FileContent::Large(_)));
        app.push_tab(MainTabKind::File(file_tab));
        let _ = render_to_buffer(&mut app, 120, 30);
        app.retain_layouts();
    }
    assert!(
        !app.task_artifact_preview_cache.contains_key(&tab_id),
        "retain_layouts must have evicted the hidden TaskTab preview cache"
    );

    // Return to the evicted TaskTab: the first frame renders the placeholder without
    // clobbering view.scroll, view.folds.anchor, or tab.output.content_scroll.
    app.activate_tab_by_id(tab_id);
    let placeholder_text = buffer_to_text(&render_to_buffer(&mut app, 120, 30));
    assert!(
        placeholder_text.contains("Loading preview...")
            || app
                .task_artifact_preview_cache
                .get(&tab_id)
                .is_some_and(|cache| cache.line_count > 50),
        "{placeholder_text}"
    );
    assert_eq!(
        match &app.tab_by_id(tab_id).unwrap().kind {
            MainTabKind::Task(task_tab) => task_tab.output.content_scroll,
            _ => unreachable!(),
        },
        saved_scroll,
        "placeholder frame must not clobber tab.output.content_scroll"
    );
    assert_eq!(
        app.task_artifact_views
            .get(&tab_id)
            .and_then(|views| views.get(&large_transcript_path))
            .and_then(|view| view.folds.anchor),
        Some(test_anchor),
        "placeholder frame must not clobber view.folds.anchor"
    );

    // Wait for background layout worker to complete and verify exact top row is restored.
    let deadline = Instant::now() + Duration::from_secs(10);
    let restored_buffer = loop {
        let buffer = render_to_buffer(&mut app, 120, 30);
        let ready = app
            .task_artifact_preview_cache
            .get(&tab_id)
            .is_some_and(|cache| {
                cache.key.path == large_transcript_path
                    && !matches!(cache.key.file, FileSignature::Session(0))
                    && cache.line_count > 50
            })
            && !app
                .artifact_jobs
                .get(&tab_id)
                .is_some_and(|job| job.loading);
        if ready {
            break buffer;
        }
        assert!(
            Instant::now() < deadline,
            "timed out re-laying out evicted transcript"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let restored_top_row = buffer_row_text(
        &restored_buffer,
        content_area.y,
        content_area.x,
        content_area.width,
    );
    assert_eq!(restored_top_row, expected_top_row);
}

#[test]
fn active_task_tab_non_destructive_clamp_scroll_responsiveness_and_cross_pane_reuse() {
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let dashboard_id = app.active_tab_id().expect("dashboard tab");
    let (key, id) = seed_detached_active_task(&mut app, &root, "test");
    app.active_tasks.get_mut(&key).unwrap().phase = crate::tui::ActiveTaskPhase::Running;
    app.refresh_tasks();
    app.selected_task_card = Some(TaskCardSelection::Active(key));
    app.open_active_task_tab();
    let live_tab_id = active_tab_id(&app);
    send_step_started(&mut app, key, id);
    let lines = (1..=60)
        .map(|i| format!("- live line {i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.handle_task_event(
        key,
        TaskEvent::Harness(
            crate::harness_adapters::HarnessStreamEvent::SemanticTranscript {
                step_id: "step".into(),
                event: TranscriptEvent::agent(lines),
            },
        ),
    );

    // Render at shorter height (20) and scroll up slightly above bottom.
    let _ = render_to_buffer(&mut app, 120, 20);
    app.scroll_task_transcript_by_id(live_tab_id, -1, 3);
    let _ = render_to_buffer(&mut app, 120, 20);
    let desired_top = app
        .transcript_fold_states
        .get(&live_tab_id)
        .and_then(|state| state.paused_top)
        .expect("paused_top recorded");
    assert!(
        matches!(
            app.tab_by_id(live_tab_id).map(|t| &t.kind),
            Some(MainTabKind::ActiveTask(run)) if !run.follow_tail
        ),
        "ActiveTask must stay paused"
    );

    // Temporarily render taller (height 40) where max_scroll < desired_top.
    let _ = render_to_buffer(&mut app, 120, 40);
    assert_eq!(
        app.transcript_fold_states
            .get(&live_tab_id)
            .and_then(|state| state.paused_top),
        Some(desired_top),
        "temporary height growth must not overwrite paused_top"
    );
    assert!(
        matches!(
            app.tab_by_id(live_tab_id).map(|t| &t.kind),
            Some(MainTabKind::ActiveTask(run)) if !run.follow_tail
        ),
        "temporary height growth must not flip follow_tail"
    );

    // Returning to height 20 restores exact top row.
    let _ = render_to_buffer(&mut app, 120, 20);
    assert_eq!(
        app.transcript_fold_states
            .get(&live_tab_id)
            .and_then(|state| state.paused_top),
        Some(desired_top)
    );

    // While clamped at height 40, the first scroll-up tick must move immediately from clamped top.
    let _ = render_to_buffer(&mut app, 120, 40);
    let taller_height = usize::from(
        app.task_artifact_preview_area_for_tab(live_tab_id)
            .expect("taller content area")
            .height,
    );
    let line_count = app
        .active_tasks
        .get(&key)
        .unwrap()
        .semantic_transcript
        .render_cache
        .as_ref()
        .unwrap()
        .line_count;
    let taller_max = line_count.saturating_sub(taller_height.max(1));
    assert!(desired_top > taller_max);
    app.scroll_task_transcript_by_id(live_tab_id, -1, 1);
    assert_eq!(
        app.transcript_fold_states
            .get(&live_tab_id)
            .and_then(|state| state.paused_top),
        Some(taller_max.saturating_sub(1)),
        "first scroll-up tick from clamped frame must move immediately"
    );

    // Cross-pane reuse: split active tab into pane 2, focus Dashboard in pane 1,
    // and invoke open_active_task_tab() -> reuses pane 2's tab without spawning a duplicate.
    let _ = render_to_buffer(&mut app, 140, 30);
    app.split_active_pane(PaneAxis::Horizontal);
    assert_eq!(app.pane_tree.leaf_count(), 2);
    app.activate_tab_by_id(dashboard_id);
    app.selected_task_card = Some(TaskCardSelection::Active(key));
    let tabs_before = app.tabs.len();
    app.open_active_task_tab();
    assert_eq!(
        app.tabs.len(),
        tabs_before,
        "open_active_task_tab must reuse the existing tab across panes"
    );
    assert_eq!(app.active_tab_id(), Some(live_tab_id));
}
