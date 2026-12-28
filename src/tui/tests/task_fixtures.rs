use super::*;

pub(super) fn write_task(root: &Utf8Path, workflow_id: &str, updated_at: OffsetDateTime) {
    let mut metadata =
        TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.updated_at = updated_at;
    metadata.steps = vec![StepTaskMetadata {
        id: "step".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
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
    let task_dir = task_root(root, metadata.id);
    fs::create_dir_all(&task_dir).unwrap();
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
}

pub(super) fn write_task_with_status(
    root: &Utf8Path,
    workflow_id: &str,
    status: TaskStatus,
    step_status: StepStatus,
    updated_at: OffsetDateTime,
) -> uuid::Uuid {
    let mut metadata =
        TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = status;
    metadata.updated_at = updated_at;
    metadata.steps = vec![StepTaskMetadata {
        id: "step".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: step_status,
        pending_question: None,
        attempts: 1,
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
    let task_id = metadata.id;
    let task_dir = task_root(root, task_id);
    fs::create_dir_all(&task_dir).unwrap();
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
    task_id
}

pub(super) fn write_completed_ask_task(
    root: &Utf8Path,
    workflow_id: &str,
    prompt: &str,
    answer: &str,
) -> (uuid::Uuid, Utf8PathBuf) {
    write_completed_markdown_result_task(root, workflow_id, "ask", prompt, answer)
}

pub(super) fn write_completed_markdown_result_task(
    root: &Utf8Path,
    workflow_id: &str,
    step_id: &str,
    prompt: &str,
    answer: &str,
) -> (uuid::Uuid, Utf8PathBuf) {
    let mut metadata = TaskMetadata::new(
        workflow_id,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: prompt.to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: step_id.to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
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
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store.write_markdown_artifact(step_id, answer).unwrap();
    (task_id, store.root().to_path_buf())
}

pub(super) fn write_completed_feature_suggestions_task(
    root: &Utf8Path,
    artifact: serde_json::Value,
) -> (uuid::Uuid, Utf8PathBuf) {
    let mut metadata = TaskMetadata::new(
        crate::workflows::SUGGEST_FEATURES_WORKFLOW_ID,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "git workflow".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: crate::workflows::SUGGEST_FEATURES_STEP_ID.to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some(format!(
            "artifacts/{}.json",
            crate::workflows::SUGGEST_FEATURES_STEP_ID
        )),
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
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let schema = serde_json::to_value(schemars::schema_for!(FeatureSuggestionsResult)).unwrap();
    store
        .write_artifact(
            crate::workflows::SUGGEST_FEATURES_STEP_ID,
            &artifact,
            &schema,
        )
        .unwrap();
    (task_id, store.root().to_path_buf())
}

pub(super) fn audit_module_json<P>(
    name: impl Into<String>,
    paths: impl IntoIterator<Item = P>,
) -> serde_json::Value
where
    P: Into<String>,
{
    let name = name.into();
    let description = format!("{name} subsystem");
    let rationale = format!("{name} owns a distinct audit boundary.");
    json!({
        "name": name,
        "description": description,
        "paths": paths.into_iter().map(Into::into).collect::<Vec<String>>(),
        "rationale": rationale,
    })
}

pub(super) fn write_completed_audit_codebase_modules_task(
    root: &Utf8Path,
    prompt: &str,
    artifact: serde_json::Value,
) -> (uuid::Uuid, Utf8PathBuf) {
    let mut metadata = TaskMetadata::new(
        crate::workflows::AUDIT_CODEBASE_MODULES_WORKFLOW_ID,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: prompt.to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: crate::workflows::AUDIT_CODEBASE_MODULES_STEP_ID.to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some(format!(
            "artifacts/{}.json",
            crate::workflows::AUDIT_CODEBASE_MODULES_STEP_ID
        )),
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
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let schema = serde_json::to_value(schemars::schema_for!(AuditCodebaseModulesResult)).unwrap();
    store
        .write_artifact(
            crate::workflows::AUDIT_CODEBASE_MODULES_STEP_ID,
            &artifact,
            &schema,
        )
        .unwrap();
    (task_id, store.root().to_path_buf())
}

pub(super) fn write_completed_audit_codebase_prompt_task(
    root: &Utf8Path,
    artifact: serde_json::Value,
) -> (uuid::Uuid, Utf8PathBuf) {
    let mut metadata = TaskMetadata::new(
        crate::workflows::AUDIT_CODEBASE_PROMPT_WORKFLOW_ID,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "Refine audit prompt".to_owned(),
            target: root.to_path_buf(),
            input: Some(json!({
                "audit_codebase": {
                    "kind": "prompt_refinement"
                }
            })),
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: crate::workflows::AUDIT_CODEBASE_PROMPT_STEP_ID.to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some(format!(
            "artifacts/{}.json",
            crate::workflows::AUDIT_CODEBASE_PROMPT_STEP_ID
        )),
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
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let schema = serde_json::to_value(schemars::schema_for!(AuditCodebasePromptResult)).unwrap();
    store
        .write_artifact(
            crate::workflows::AUDIT_CODEBASE_PROMPT_STEP_ID,
            &artifact,
            &schema,
        )
        .unwrap();
    (task_id, store.root().to_path_buf())
}

pub(super) fn write_completed_audit_codebase_summary_task(
    root: &Utf8Path,
    artifact: serde_json::Value,
) -> (uuid::Uuid, Utf8PathBuf) {
    write_completed_audit_codebase_summary_task_with_action(
        root,
        artifact,
        AuditFindingsAction::Dialog,
    )
}

pub(super) fn write_completed_audit_codebase_summary_task_with_action(
    root: &Utf8Path,
    artifact: serde_json::Value,
    findings_action: AuditFindingsAction,
) -> (uuid::Uuid, Utf8PathBuf) {
    write_completed_audit_codebase_summary_task_with_action_and_min_severity(
        root,
        artifact,
        findings_action,
        None,
    )
}

pub(super) fn write_completed_audit_codebase_summary_task_with_action_and_min_severity(
    root: &Utf8Path,
    mut artifact: serde_json::Value,
    findings_action: AuditFindingsAction,
    min_severity: Option<AuditSeverity>,
) -> (uuid::Uuid, Utf8PathBuf) {
    let mut audit_metadata = json!({
        "kind": "summary",
        "findings_action": findings_action.as_str(),
        "selected_workflow_id": "plan_implement_review",
        "selected_task_options": TaskOptions::default(),
    });
    if let Some(min_severity) = min_severity {
        audit_metadata
            .as_object_mut()
            .unwrap()
            .insert("min_severity".to_owned(), json!(min_severity.as_str()));
    }
    let mut metadata = TaskMetadata::new(
        crate::workflows::AUDIT_CODEBASE_SUMMARY_WORKFLOW_ID,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "Synthesize audit".to_owned(),
            target: root.to_path_buf(),
            input: Some(json!({
                "audit_codebase": audit_metadata
            })),
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: crate::workflows::AUDIT_CODEBASE_SUMMARY_STEP_ID.to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: Some(format!(
            "artifacts/{}.json",
            crate::workflows::AUDIT_CODEBASE_SUMMARY_STEP_ID
        )),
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
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    artifact
        .as_object_mut()
        .expect("V2 audit summary object")
        .entry("gaps")
        .or_insert_with(|| json!([]));
    let schema = serde_json::to_value(schemars::schema_for!(AuditCodebaseSummaryResult)).unwrap();
    store
        .write_artifact(
            crate::workflows::AUDIT_CODEBASE_SUMMARY_STEP_ID,
            &artifact,
            &schema,
        )
        .unwrap();
    (task_id, store.root().to_path_buf())
}

pub(super) fn mark_audit_codebase_task_metadata(
    task_dir: &Utf8Path,
    parent_task_id: Option<uuid::Uuid>,
    kind: &str,
) {
    let path = task_metadata_path(task_dir);
    let mut metadata: TaskMetadata = read_json(&path).unwrap();
    metadata.parent_subtask = parent_task_id.map(|parent_task_id| TaskParentSubtask {
        workflow: None,
        parent_task_id,
        index: 1,
        total: 1,
        title: format!("{kind} child"),
        previous_sibling_id: None,
    });
    let target = metadata.target.clone();
    let input = metadata.input.get_or_insert_with(|| WorkflowInput {
        user_prompt: kind.to_owned(),
        target,
        input: None,
        image_attachments: Vec::new(),
    });
    input.input = Some(json!({
        "audit_codebase": {
            "kind": kind
        }
    }));
    write_json(&path, &metadata).unwrap();
}

pub(super) fn uuid_set_from_json_array(value: &serde_json::Value) -> BTreeSet<uuid::Uuid> {
    value
        .as_array()
        .expect("uuid array")
        .iter()
        .map(|value| uuid::Uuid::parse_str(value.as_str().expect("uuid string")).unwrap())
        .collect()
}

pub(super) fn write_step_error_task(
    root: &Utf8Path,
    workflow_id: &str,
    status: TaskStatus,
    step_errors: &[(&str, Option<&str>)],
) -> (uuid::Uuid, Utf8PathBuf) {
    let mut metadata = TaskMetadata::new(
        workflow_id,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: workflow_id.to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = status;
    metadata.steps = step_errors
        .iter()
        .map(|(step_id, error)| StepTaskMetadata {
            id: (*step_id).to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: if error.is_some() {
                StepStatus::Failed
            } else {
                StepStatus::Completed
            },
            pending_question: None,
            attempts: 1,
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
            error: error.map(str::to_owned),
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        })
        .collect();
    record_test_step_executions(&mut metadata);
    let task_id = metadata.id;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    for (step_id, error) in step_errors {
        if let Some(error) = error {
            store
                .write_logs(step_id, &format!("{step_id} stdout\n"), "")
                .unwrap();
            write_test_execution_transcript(
                &store,
                step_id,
                &format!("# {step_id} transcript\n\n{error}\n"),
            );
        }
    }
    (task_id, store.root().to_path_buf())
}

pub(super) fn seed_active_task_for_finished_task(
    app: &mut TuiApp,
    task_id: uuid::Uuid,
    task_dir: Utf8PathBuf,
) -> TaskKey {
    let (task_key, _) = seed_active_task_tab(app, "finished run");
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(task_dir);
    task_key
}

pub(super) fn finish_task_ok(
    app: &mut TuiApp,
    task_key: TaskKey,
    task_id: uuid::Uuid,
    task_dir: Utf8PathBuf,
    status: TaskStatus,
) {
    app.handle_tui_message(TuiMessage::Task(TuiTaskMessage::Finished {
        task_key,
        result: Ok(crate::task_runner::TaskOutcome {
            task_id,
            status,
            task_dir,
        }),
    }));
}

pub(super) fn confirm_dashboard_abort_for_task(
    app: &mut TuiApp,
    task_key: TaskKey,
    app_tx: &mpsc::UnboundedSender<TuiMessage>,
    log_tx: &mpsc::UnboundedSender<TaskEvent>,
) {
    app.activate_dashboard_card_action(
        TaskCardSelection::Active(task_key),
        DashboardCardAction::Abort,
        app_tx,
    );
    let action = app
        .confirmation
        .take()
        .expect("dashboard abort confirmation")
        .1;
    assert!(!app.execute_confirmed(action, app_tx, log_tx).unwrap());
    let active = app.active_tasks.get(&task_key).expect("active task");
    assert!(active.cancellation_token.is_cancelled());
    assert!(active.suppress_step_failure_dialog_on_finish);
    assert_eq!(app.status_message.as_deref(), Some("abort requested"));
}

pub(super) fn single_artifact_recent_task(
    root: &Utf8Path,
    step_id: &str,
    artifact: &str,
    content: &str,
) -> (RecentTask, Utf8PathBuf) {
    let mut metadata = TaskMetadata::new("test", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: step_id.to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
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
    let execution_dir = metadata.step_executions[0].execution_dir.clone();
    let requested_name = Utf8Path::new(artifact)
        .file_name()
        .expect("test artifact has a file name");
    let file_name = match requested_name {
        _ if requested_name.ends_with(".json") => "output.json",
        "transcript.md" => "transcript.md",
        _ if requested_name.ends_with(".md") && step_id == "plan" => "plan.md",
        _ if requested_name.ends_with(".md") => "output.md",
        name => name,
    };
    let artifact = format!("{execution_dir}/{file_name}");
    metadata.steps[0].artifact = Some(artifact.clone());
    metadata.step_executions[0]
        .artifact_paths
        .push(artifact.clone());
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let artifact_path = store.root().join(&artifact);
    fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
    fs::write(&artifact_path, content).unwrap();
    (
        RecentTask {
            metadata,
            task_dir: store.root().to_path_buf(),
        },
        artifact_path,
    )
}

pub(super) fn record_test_step_executions(metadata: &mut TaskMetadata) {
    metadata.step_executions.clear();
    let started_at = OffsetDateTime::now_utc();
    let executions = metadata
        .steps
        .iter()
        .filter(|step| {
            step.attempts > 0 || !matches!(step.status, StepStatus::Pending | StepStatus::Skipped)
        })
        .map(|step| {
            (
                step.id.clone(),
                step.attempts.max(1),
                step.status,
                step.completed_at,
            )
        })
        .collect::<Vec<_>>();
    for (step_id, attempts, status, completed_at) in executions {
        for attempt in 1..=attempts {
            metadata.record_step_execution_start(&step_id, attempt, started_at);
            let sequence = metadata
                .step_executions
                .last()
                .expect("step execution was recorded")
                .sequence;
            let finished = matches!(
                status,
                StepStatus::Completed | StepStatus::Failed | StepStatus::Skipped
            ) || attempt < attempts;
            if finished {
                metadata.complete_step_execution(sequence, completed_at.unwrap_or(started_at));
            }
        }
    }
}

pub(super) fn retain_step_worktree(
    run: &mut RecentTask,
    root: &Utf8Path,
    step_id: &str,
) -> Utf8PathBuf {
    let worktree = root.join(format!("{step_id}-worktree"));
    fs::create_dir_all(&worktree).unwrap();
    run.metadata
        .steps
        .iter_mut()
        .find(|step| step.id == step_id)
        .unwrap_or_else(|| panic!("missing step {step_id}"))
        .worktree = Some(worktree.clone());
    worktree
}

pub(super) fn text_line_strings(text: &ratatui::text::Text<'_>) -> Vec<String> {
    text.lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect()
}

pub(super) fn single_step_transcript_recent_task(
    root: &Utf8Path,
    attempts: u32,
    auxiliary_artifacts: Vec<StepAuxiliaryArtifact>,
) -> (RecentTask, ArtifactStore) {
    let mut metadata = TaskMetadata::new("test", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.steps = vec![StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts,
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
    let store = ArtifactStore::create(root, &metadata).unwrap();
    (
        RecentTask {
            metadata,
            task_dir: store.root().to_path_buf(),
        },
        store,
    )
}

pub(super) fn active_transcript_recent_task(
    root: &Utf8Path,
    steps: &[(&str, StepStatus)],
) -> (RecentTask, ArtifactStore) {
    let mut metadata = TaskMetadata::new("test", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = if steps
        .iter()
        .any(|(_, status)| matches!(status, StepStatus::Running | StepStatus::WaitingForUser))
    {
        TaskStatus::Running
    } else {
        TaskStatus::Completed
    };
    metadata.steps = steps
        .iter()
        .map(|(step_id, status)| StepTaskMetadata {
            id: (*step_id).to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: *status,
            pending_question: None,
            attempts: 1,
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
        })
        .collect();
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(root, &metadata).unwrap();
    (
        RecentTask {
            metadata,
            task_dir: store.root().to_path_buf(),
        },
        store,
    )
}

pub(super) fn attach_active_task_tab_to_recent_task(
    app: &mut TuiApp,
    task_key: TaskKey,
    run: RecentTask,
) {
    let task_id = run.metadata.id;
    let task_dir = run.task_dir.clone();
    app.recent_tasks = vec![run];
    if let Some(MainTabKind::ActiveTask(tab)) = active_tab_kind_mut(app) {
        tab.task_id = Some(task_id);
    }
    let active = app.active_tasks.get_mut(&task_key).unwrap();
    active.task_id = Some(task_id);
    active.task_dir = Some(task_dir);
}

pub(super) fn task_output_entry_labels(entries: &[TaskOutputEntry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            TaskOutputEntry::File { label, .. } => Some(label.clone()),
            TaskOutputEntry::LiveTranscript { .. } => Some("transcript.md".to_owned()),
            TaskOutputEntry::Folder { .. } | TaskOutputEntry::History => None,
        })
        .collect()
}

pub(super) fn task_output_folder_labels(entries: &[TaskOutputEntry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            TaskOutputEntry::History => Some("Execution history".into()),
            TaskOutputEntry::Folder { label, .. } => Some(label.clone()),
            TaskOutputEntry::File { .. } | TaskOutputEntry::LiveTranscript { .. } => None,
        })
        .collect()
}

pub(super) fn task_output_file_labels_and_paths(
    entries: &[TaskOutputEntry],
) -> Vec<(String, String)> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            TaskOutputEntry::File { label, path, .. } => Some((label.clone(), path.clone())),
            TaskOutputEntry::LiveTranscript { .. }
            | TaskOutputEntry::Folder { .. }
            | TaskOutputEntry::History => None,
        })
        .collect()
}

pub(super) fn transcript_artifact_fixture(prefix: &str, count: usize) -> String {
    let lines = (0..count)
        .map(|index| format!("{prefix} {index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("\n=== Harness attempt ===\nstep: implement\n\nHarness output:\n{lines}\n")
}

pub(super) fn encoded_transcript(event: &TranscriptEvent) -> String {
    encode_transcript_event(event).unwrap()
}

pub(super) fn write_test_execution_transcript(store: &ArtifactStore, step_id: &str, text: &str) {
    let path = store.transcript_artifact_path(step_id);
    fs::create_dir_all(path.parent().expect("execution transcript parent")).unwrap();
    fs::write(path, text).unwrap();
}

pub(super) fn write_test_latest_execution_transcript(store: &ArtifactStore, text: &str) {
    let path = store.transcript_path();
    fs::create_dir_all(path.parent().expect("execution transcript parent")).unwrap();
    fs::write(path, text).unwrap();
}

pub(super) fn write_test_raw_artifact(store: &ArtifactStore, step_id: &str, text: &str) {
    let path = store.artifact_path(step_id);
    fs::create_dir_all(path.parent().expect("execution artifact parent")).unwrap();
    fs::write(path, text).unwrap();
}

pub(in crate::tui) fn waiting_question_task_with_id(
    root: &Utf8Path,
    task_id: Option<uuid::Uuid>,
    workflow_id: &str,
    step_id: &str,
    question: &str,
    presentation: UserQuestionPresentation,
    created_at: OffsetDateTime,
) -> RecentTask {
    let artifact = match &presentation {
        UserQuestionPresentation::Question => None,
        UserQuestionPresentation::Checkpoint { step }
        | UserQuestionPresentation::ReviewApproval { review_step: step } => {
            Some(format!("artifacts/{step}.json"))
        }
        UserQuestionPresentation::PlanApproval { plan_step } => {
            Some(format!("artifacts/{plan_step}.md"))
        }
        UserQuestionPresentation::Failure { .. } => None,
        UserQuestionPresentation::ConflictScopeApproval { .. }
        | UserQuestionPresentation::GitConflictResolution { .. } => None,
    };
    let is_git_conflict_resolution = matches!(
        &presentation,
        UserQuestionPresentation::GitConflictResolution { .. }
    );
    let git_conflict_step_id = match &presentation {
        UserQuestionPresentation::ConflictScopeApproval { step }
        | UserQuestionPresentation::GitConflictResolution { step } => Some(step.clone()),
        _ => None,
    };
    let mut metadata =
        TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
    if let Some(task_id) = task_id {
        metadata.id = task_id;
    }
    metadata.status = TaskStatus::WaitingForUser;
    metadata.created_at = created_at;
    metadata.updated_at = created_at;
    if matches!(
        presentation,
        UserQuestionPresentation::ReviewApproval { .. }
    ) {
        metadata.set_test_graph(workflow_render_test_graph());
    }
    if is_git_conflict_resolution {
        let tests_step = crate::workflows::types::Step::tool::<RunTestsResult>(
            "tests",
            ToolSpec::RunTests {
                commands: vec![vec!["forgra-noop-check".to_owned()]],
            },
            Vec::new(),
            StepMode::ReadOnly,
        )
        .unwrap();
        let git_step_id = git_conflict_step_id.as_deref().expect("git conflict step");
        let mut git_step = crate::workflows::types::Step::tool::<CommitMessage>(
            git_step_id,
            ToolSpec::Git {
                tests_step: "tests".to_owned(),
                commands: vec![vec!["forgra-noop-check".to_owned()]],
            },
            vec!["tests".to_owned()],
            StepMode::Mutating,
        )
        .unwrap();
        git_step.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
        metadata.set_test_graph(
            WorkflowGraph::builder()
                .steps([tests_step, git_step])
                .final_step(git_step_id)
                .build()
                .unwrap(),
        );
    }
    let failure_steps = if let UserQuestionPresentation::Failure { step } = &presentation {
        let source_step_id = format!("{step}_source");
        let source_step = Step::harness::<GateResult>(
            source_step_id.clone(),
            HarnessKind::FakeCodex,
            "synthetic failure source",
            Vec::new(),
            StepMode::ReadOnly,
            Duration::from_secs(1),
            PermissionPosture::ReadOnly,
        )
        .unwrap();
        let gate_step = if workflow_id == "git_failure" {
            let mut git = Step::tool::<CommitMessage>(
                step.clone(),
                ToolSpec::Git {
                    tests_step: source_step_id.clone(),
                    commands: Vec::new(),
                },
                vec![source_step_id],
                StepMode::Mutating,
            )
            .unwrap();
            git.prompt_catalog_id = "workflow.plan_implement_review.git".into();
            git
        } else if workflow_id == "plan_failure" {
            Step::harness_markdown(
                step.clone(),
                HarnessKind::FakeCodex,
                "plan",
                vec![source_step_id],
                StepMode::ReadOnly,
                Duration::from_secs(1),
                PermissionPosture::ReadOnly,
            )
            .unwrap()
            .with_harness_role(crate::workflows::types::HarnessRole::WorkflowPlan)
        } else if workflow_id == "replan_failure" {
            Step::harness_markdown(
                step.clone(),
                HarnessKind::FakeCodex,
                "replan",
                vec![source_step_id],
                StepMode::ReadOnly,
                Duration::from_secs(1),
                PermissionPosture::ReadOnly,
            )
            .unwrap()
            .with_harness_role(crate::workflows::types::HarnessRole::Replan)
        } else {
            Step::tool::<GateResult>(
                step.clone(),
                ToolSpec::Gate {
                    artifact: source_step_id.clone(),
                },
                vec![source_step_id],
                StepMode::ReadOnly,
            )
            .unwrap()
        };
        metadata.set_test_graph(
            WorkflowGraph::builder()
                .steps([source_step.clone(), gate_step.clone()])
                .final_step(step.as_str())
                .build()
                .unwrap(),
        );
        Some((source_step, gate_step))
    } else {
        None
    };
    let referenced_step_id = match &presentation {
        UserQuestionPresentation::Checkpoint { step } => Some(step.as_str()),
        UserQuestionPresentation::ReviewApproval { review_step } => Some(review_step.as_str()),
        UserQuestionPresentation::PlanApproval { plan_step } => Some(plan_step.as_str()),
        UserQuestionPresentation::ConflictScopeApproval { step }
        | UserQuestionPresentation::GitConflictResolution { step } => Some(step.as_str()),
        UserQuestionPresentation::Question | UserQuestionPresentation::Failure { .. } => None,
    }
    .filter(|referenced| *referenced != step_id);
    metadata.steps = if let Some((source_step, gate_step)) = &failure_steps {
        let mut source_meta = StepTaskMetadata::pending(source_step);
        source_meta.attempts = 1;
        source_meta.mark_completed(format!("artifacts/{}.json", source_step.id));
        let mut gate_meta = StepTaskMetadata::pending(gate_step);
        gate_meta.harness = Some(HarnessKind::FakeCodex);
        gate_meta.status = StepStatus::WaitingForUser;
        gate_meta.attempts = 1;
        vec![source_meta, gate_meta]
    } else {
        let mut steps = Vec::new();
        if let Some(referenced_step_id) = referenced_step_id {
            steps.push(StepTaskMetadata {
                id: referenced_step_id.to_owned(),
                harness: Some(HarnessKind::FakeCodex),
                mode: StepMode::ReadOnly,
                status: StepStatus::Completed,
                pending_question: None,
                attempts: 1,
                worktree: None,
                artifact: artifact.clone(),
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
            });
        }
        steps.push(StepTaskMetadata {
            id: step_id.to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: if is_git_conflict_resolution {
                StepMode::Mutating
            } else {
                StepMode::ReadOnly
            },
            status: StepStatus::WaitingForUser,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: referenced_step_id.is_none().then_some(artifact).flatten(),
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
        });
        steps
    };
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(root, &metadata).unwrap();
    if let Some((source_step, _)) = &failure_steps {
        store
            .write_artifact(
                &source_step.id,
                &serde_json::json!({
                    "passed": false,
                    "summary": "checkpoint failure"
                }),
                &source_step.output_schema,
            )
            .unwrap();
    }
    match &presentation {
        UserQuestionPresentation::Question => {}
        UserQuestionPresentation::Checkpoint { step } => {
            store
                .write_artifact(
                    step,
                    &serde_json::json!({"summary": "checkpoint artifact"}),
                    &serde_json::json!({"type": "object"}),
                )
                .unwrap();
        }
        UserQuestionPresentation::ReviewApproval { review_step } => {
            store
                .write_artifact(
                    review_step,
                    &serde_json::json!({"blockers": [{"impact":"high","issue":"checkpoint artifact"}]}),
                    &serde_json::json!({"type": "object"}),
                )
                .unwrap();
        }
        UserQuestionPresentation::PlanApproval { plan_step } => {
            store
                .write_markdown_artifact(plan_step, "## Generated plan\n- approve it")
                .unwrap();
        }
        UserQuestionPresentation::Failure { step } => {
            let mut metadata = store.read_metadata().unwrap();
            metadata
                .update_step(step, |step_meta| {
                    step_meta.error = Some("checkpoint failure".to_owned());
                })
                .unwrap();
            store.replace_metadata(&metadata).unwrap();
            store
                .write_logs(step, "failure stdout\n", "failure stderr\n")
                .unwrap();
        }
        UserQuestionPresentation::ConflictScopeApproval { .. } => {}
        UserQuestionPresentation::GitConflictResolution { step } => {
            let artifact_path = store
                .write_step_auxiliary_json_artifact(
                    step,
                    "conflict_resolution_result.json",
                    &GitConflictResolutionCheckpoint {
                        summary: "resolved README".to_owned(),
                        originally_conflicted_paths: vec!["README.md".to_owned()],
                        status_porcelain: "M  README.md\n".to_owned(),
                        file_line_stats: None,
                    },
                )
                .unwrap();
            let mut current = store.read_metadata().unwrap();
            current
                .ensure_step_auxiliary_artifact(
                    step,
                    "conflict_resolution_result.json",
                    artifact_path,
                    StepAuxiliaryArtifactKind::Output,
                )
                .unwrap();
            store.replace_metadata(&current).unwrap();
        }
    }
    store
        .write_question(
            step_id,
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": step_id,
                "question": question,
                "presentation": presentation,
                "options": [
                    {"label": "Proceed", "description": "Continue.", "recommended": true}
                ],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    }
}

pub(super) fn write_review_artifact(run: &RecentTask, value: serde_json::Value) {
    write_json(step_artifact_path(run, "review"), &value).unwrap();
}

pub(super) fn step_artifact_path(run: &RecentTask, step_id: &str) -> Utf8PathBuf {
    if let Some(artifact) = run
        .metadata
        .step(step_id)
        .and_then(|step| step.artifact.as_deref())
    {
        return run.task_dir.join(artifact);
    }
    let execution = run
        .metadata
        .latest_step_execution(step_id)
        .unwrap_or_else(|| panic!("{step_id} execution"));
    ["plan.md", "output.md", "output.json"]
        .into_iter()
        .map(|file_name| run.task_dir.join(&execution.execution_dir).join(file_name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("{step_id} artifact file"))
}

pub(super) fn pending_question_path(run: &RecentTask, step_id: &str) -> Utf8PathBuf {
    run.task_dir.join(
        run.metadata
            .step(step_id)
            .and_then(|step| step.pending_question.as_deref())
            .unwrap_or_else(|| panic!("pending {step_id} question")),
    )
}

pub(super) fn implementation_checkpoint_task(
    root: &Utf8Path,
    changed_files: &[&str],
) -> RecentTask {
    let run = waiting_question_task_with_id(
        root,
        None,
        "checkpoint",
        "implement",
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: "implement".to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        step_artifact_path(&run, "implement"),
        &json!({
            "summary": "Implemented the requested changes.",
            "changed_files": changed_files,
            "file_line_stats": null,
            "validation_summary": "tests not run",
            "patch_artifact": "01-implement/patch.patch"
        }),
    )
    .unwrap();
    let question_path = pending_question_path(&run, "implement");
    let mut question: serde_json::Value = read_json(&question_path).unwrap();
    question["output_schema"] = json!({
        "title": "ImplementationResult",
        "type": "object"
    });
    write_json(&question_path, &question).unwrap();
    run
}

pub(super) fn blocked_commit_message_checkpoint_task(root: &Utf8Path, step_id: &str) -> RecentTask {
    let run = waiting_question_task_with_id(
        root,
        None,
        "checkpoint",
        step_id,
        "Step completed. Continue, retry, or stop the workflow.",
        UserQuestionPresentation::Checkpoint {
            step: step_id.to_owned(),
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(1),
    );
    write_json(
        step_artifact_path(&run, step_id),
        &json!({"subject": "Fix issue", "body": "Details\nSecond line"}),
    )
    .unwrap();
    let mut metadata = run.metadata;
    metadata.status = TaskStatus::Blocked;
    metadata
        .update_step(step_id, |step| {
            step.status = StepStatus::Blocked;
            step.error = Some("checkpoint blocked the workflow".to_owned());
        })
        .unwrap();
    let step = Step::harness::<CommitMessage>(
        step_id,
        HarnessKind::FakeCodex,
        step_id,
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    metadata.set_test_graph(WorkflowGraph::new(vec![step]).unwrap());
    let store = ArtifactStore::find_from(root, metadata.id).unwrap();
    store.replace_metadata(&metadata).unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    }
}

pub(super) fn attach_implementation_worktree(
    root: &Utf8Path,
    run: &mut RecentTask,
) -> (ArtifactStore, Utf8PathBuf) {
    let worktree = crate::git::GitRepo::require(root)
        .unwrap()
        .create_worktree(run.metadata.id, "implement")
        .unwrap();
    run.metadata.step_mut("implement").unwrap().worktree = Some(worktree.clone());
    let store = ArtifactStore::find_from(root, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    (store, worktree)
}

pub(super) fn dashboard_recent_task(
    root: &Utf8Path,
    workflow_id: &str,
    status: TaskStatus,
) -> RecentTask {
    let mut metadata = TaskMetadata::new(
        workflow_id,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: workflow_id.to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = status;
    metadata.updated_at = OffsetDateTime::now_utc();
    metadata.steps = vec![StepTaskMetadata {
        id: "step".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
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
    RecentTask {
        task_dir: task_root(root, metadata.id),
        metadata,
    }
}

pub(super) fn dashboard_subtask_group_tasks(
    root: &Utf8Path,
    parent_status: TaskStatus,
    first_status: TaskStatus,
    second_status: TaskStatus,
) -> (RecentTask, RecentTask, RecentTask) {
    let mut parent = dashboard_recent_task(root, "__subtask_group", parent_status);
    parent.metadata.input = None;
    parent.metadata.kind = TaskKind::SubtaskGroup {
        title: "Parent task".to_owned(),
    };
    parent.metadata.steps = Vec::new();

    let mut first = dashboard_recent_task(root, "first child", first_status);
    first.metadata.steps[0].id = "done".to_owned();
    first.metadata.steps[0].status = step_status_for_task_status(first_status);
    first.metadata.parent_subtask = Some(TaskParentSubtask {
        workflow: None,
        parent_task_id: parent.metadata.id,
        index: 1,
        total: 2,
        title: "first child".to_owned(),
        previous_sibling_id: None,
    });

    let mut second = dashboard_recent_task(root, "second child", second_status);
    second.metadata.steps[0].id = "current".to_owned();
    second.metadata.steps[0].status = step_status_for_task_status(second_status);
    second.metadata.parent_subtask = Some(TaskParentSubtask {
        workflow: None,
        parent_task_id: parent.metadata.id,
        index: 2,
        total: 2,
        title: "second child".to_owned(),
        previous_sibling_id: Some(first.metadata.id),
    });

    parent.metadata.subtasks = Some(TaskSubtasks {
        workflow: None,
        parallel: false,
        children: vec![
            TaskSubtaskRef {
                task_id: first.metadata.id,
                index: 1,
                title: "first child".to_owned(),
            },
            TaskSubtaskRef {
                task_id: second.metadata.id,
                index: 2,
                title: "second child".to_owned(),
            },
        ],
    });

    (
        persist_dashboard_recent_task(root, parent),
        persist_dashboard_recent_task(root, first),
        persist_dashboard_recent_task(root, second),
    )
}

pub(super) fn step_status_for_task_status(status: TaskStatus) -> StepStatus {
    match status {
        TaskStatus::Backlog | TaskStatus::Queued | TaskStatus::WaitingForDependencies => {
            StepStatus::Pending
        }
        TaskStatus::Running => StepStatus::Running,
        TaskStatus::WaitingForUser => StepStatus::WaitingForUser,
        TaskStatus::Blocked => StepStatus::Blocked,
        TaskStatus::Failed | TaskStatus::Stopped => StepStatus::Failed,
        TaskStatus::Completed | TaskStatus::CompletedPendingDelivery => StepStatus::Completed,
    }
}

pub(super) fn persist_dashboard_recent_task(root: &Utf8Path, mut run: RecentTask) -> RecentTask {
    let store = ArtifactStore::find_from(root, run.metadata.id)
        .or_else(|_| ArtifactStore::create(root, &run.metadata))
        .unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    run.task_dir = store.root().to_path_buf();
    run
}

pub(super) fn write_dashboard_final_patch(run: &RecentTask) {
    write_dashboard_final_patch_text(run, "diff");
}

pub(super) fn write_dashboard_final_patch_text(run: &RecentTask, patch: &str) {
    let store = ArtifactStore::find_from(&run.metadata.target, run.metadata.id)
        .or_else(|_| ArtifactStore::create(&run.metadata.target, &run.metadata))
        .unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    store.write_final_patch(patch).unwrap();
}

pub(super) fn large_added_lines_patch(lines: usize) -> String {
    let mut patch = format!(
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0,0 +1,{lines} @@\n"
    );
    for line in 0..lines {
        patch.push_str(&format!("+line {line}\n"));
    }
    patch
}

pub(super) fn dashboard_priced_step(
    id: &str,
    harness: Option<HarnessKind>,
    model: &str,
    usage: StepUsageMetrics,
) -> StepTaskMetadata {
    let invocation = harness.map(|harness| StepHarnessInvocationSummary {
        step_id: id.to_owned(),
        invocation_index: 1,
        attempt: 1,
        harness,
        role: Some(HarnessRole::WorkflowPlan),
        mode: StepMode::ReadOnly,
        status: HarnessInvocationStatus::Completed,
        requested_model: Some(model.to_owned()),
        requested_effort: None,
        requested_service_tier: None,
        actual_model: Some(model.to_owned()),
        actual_effort: None,
        actual_service_tier: None,
        actual_provider: Some("openai".to_owned()),
        actual_thread_id: None,
        actual_turn_id: None,
        actual_codex_process_key: None,
        actual_codex_process_cwd: None,
        actual_codex_process_pid: None,
        actual_codex_pool_instance_id: None,
        started_at: OffsetDateTime::UNIX_EPOCH,
        completed_at: Some(OffsetDateTime::UNIX_EPOCH),
        usage,
        request_usage: Vec::new(),
    });
    StepTaskMetadata {
        id: id.to_owned(),
        harness,
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: invocation,
        usage,
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }
}

pub(super) fn completed_priced_limit_history_task(
    root: &Utf8Path,
    workflow_id: &str,
    completed_at: OffsetDateTime,
    million_read_tokens: u64,
) -> RecentTask {
    let mut run = dashboard_recent_task(root, workflow_id, TaskStatus::Completed);
    run.metadata.updated_at = completed_at;
    run.metadata.steps = vec![dashboard_priced_step(
        "plan",
        Some(HarnessKind::Codex),
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_read: million_read_tokens.saturating_mul(1_000_000),
            ..StepUsageMetrics::default()
        },
    )];
    if let Some(step) = run.metadata.steps.first_mut() {
        step.completed_at = Some(completed_at);
        if let Some(invocation) = step.latest_harness_invocation.as_mut() {
            invocation.completed_at = Some(completed_at);
        }
    }
    run
}

pub(super) fn publish_zero_baseline(app: &mut TuiApp, limits: &[HarnessLimitEntry]) {
    let mut baseline = limits.to_vec();
    for entry in &mut baseline {
        if let HarnessLimitStatus::CodexUsage(details, _) = &mut entry.status {
            for window in &mut details.windows {
                window.used_percent = 0.0;
            }
        }
    }
    publish_usage_limits(app, baseline);
}

pub(super) fn publish_usage_limits(app: &mut TuiApp, limits: Vec<HarnessLimitEntry>) {
    app.handle_tui_message(TuiMessage::Refresh(TuiRefreshMessage::HarnessLimits(
        app.harness_limits_generation,
        HarnessLimitsRefresh {
            entries: Some(limits),
            warning: None,
        },
    )));
}

pub(in crate::tui) fn codex_available_limit_entry(
    five_hour_used_percent: f64,
    weekly_used_percent: f64,
    five_hour_resets_at_epoch_secs: Option<i64>,
    weekly_resets_at_epoch_secs: Option<i64>,
) -> HarnessLimitEntry {
    HarnessLimitEntry {
        harness: HarnessKind::Codex,
        status: codex_usage_status(
            five_hour_used_percent,
            weekly_used_percent,
            five_hour_resets_at_epoch_secs,
            weekly_resets_at_epoch_secs,
            false,
        ),
    }
}

pub(super) fn cached_codex_limit_snapshot(
    estimated_at: OffsetDateTime,
    reset: Option<i64>,
) -> UsageLimitEstimateSnapshot {
    let (_temp, root) = temp_root();
    let run = completed_priced_limit_history_task(&root, "cached", estimated_at, 28);
    measured_limits(
        &limit_task_metadata(&[run], []),
        &[],
        &[codex_available_limit_entry(98.0, 0.0, reset, None)],
        estimated_at,
    )
    .0
}

pub(in crate::tui) fn dashboard_harness_invocation_audit(
    step_id: &str,
    invocation_index: u32,
    status: HarnessInvocationStatus,
    model: &str,
    usage: StepUsageMetrics,
) -> HarnessInvocationAudit {
    HarnessInvocationAudit {
        selection: None,
        step_id: step_id.to_owned(),
        invocation_index,
        attempt: 1,
        harness: HarnessKind::FakeCodex,
        role: Some(HarnessRole::Git),
        mode: StepMode::ReadOnly,
        cwd: Utf8PathBuf::from("."),
        requested_model: Some(model.to_owned()),
        requested_effort: None,
        requested_service_tier: None,
        requested_sandbox: None,
        requested_approval: None,
        image_attachments: Vec::new(),
        started_at: OffsetDateTime::UNIX_EPOCH,
        completed_at: (status != HarnessInvocationStatus::Running)
            .then_some(OffsetDateTime::UNIX_EPOCH),
        status,
        error: (status == HarnessInvocationStatus::Failed).then_some("failed".to_owned()),
        actual: Some(HarnessInvocationActual {
            model: Some(model.to_owned()),
            provider: Some("openai".to_owned()),
            ..HarnessInvocationActual::default()
        }),
        usage,
        request_usage: Vec::new(),
        idle_recoveries: 0,
        idle_recovery_notes: Vec::new(),
    }
}

pub(super) fn queued_recent_task(
    root: &Utf8Path,
    workflow_id: &str,
    created_at: OffsetDateTime,
) -> RecentTask {
    let mut metadata =
        TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Queued;
    metadata.created_at = created_at;
    metadata.updated_at = created_at;
    let store = ArtifactStore::create(root, &metadata).unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata,
    }
}

pub(super) fn queued_recent_task_with_serial(
    root: &Utf8Path,
    workflow_id: &str,
    created_at: OffsetDateTime,
    serial: bool,
) -> RecentTask {
    let mut run = queued_recent_task(root, workflow_id, created_at);
    run.metadata.serial = serial;
    write_json(task_metadata_path(&run.task_dir), &run.metadata).unwrap();
    run
}

pub(super) fn queued_mutating_recent_task(
    root: &Utf8Path,
    workflow_id: &str,
    created_at: OffsetDateTime,
    prompt: &str,
    plan: &str,
) -> RecentTask {
    let plan_step = Step::harness_markdown(
        "plan",
        HarnessKind::FakeCodex,
        "plan",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan);
    let implement_step = Step::harness::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        vec!["plan".to_owned()],
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowImplement);
    let graph = WorkflowGraph::new(vec![plan_step, implement_step]).unwrap();
    let mut metadata = TaskMetadata::new(
        workflow_id,
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: prompt.to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Queued;
    metadata.created_at = created_at;
    metadata.updated_at = created_at;
    metadata.steps = graph
        .steps()
        .iter()
        .map(StepTaskMetadata::pending)
        .collect();
    metadata.set_test_graph(graph);
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store.write_markdown_artifact("plan", plan).unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    }
}

pub(super) fn completed_readonly_recent_task(
    root: &Utf8Path,
    workflow_id: &str,
    created_at: OffsetDateTime,
) -> RecentTask {
    let mut run = queued_recent_task(root, workflow_id, created_at);
    set_recent_task_status(&mut run, TaskStatus::Completed);
    run
}

pub(super) fn completed_mutating_recent_task_with_final_patch(
    root: &Utf8Path,
    workflow_id: &str,
    created_at: OffsetDateTime,
) -> RecentTask {
    let mut run = queued_recent_task(root, workflow_id, created_at);
    let implement = Step::harness::<GateResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        Vec::new(),
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap();
    run.metadata.status = TaskStatus::Completed;
    run.metadata
        .set_test_graph(WorkflowGraph::new(vec![implement]).unwrap());
    let store = ArtifactStore::open(root, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    store
        .write_final_patch("diff --git a/file b/file\n")
        .unwrap();
    run
}

pub(super) fn completed_mutating_recent_task_without_final_patch(
    root: &Utf8Path,
    workflow_id: &str,
    created_at: OffsetDateTime,
) -> RecentTask {
    let mut run = queued_recent_task(root, workflow_id, created_at);
    let implement = Step::harness::<GateResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        Vec::new(),
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap();
    run.metadata.status = TaskStatus::Completed;
    run.metadata.updated_at = created_at;
    run.metadata
        .set_test_graph(WorkflowGraph::new(vec![implement]).unwrap());
    let store = ArtifactStore::open(root, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    run
}

pub(super) fn set_recent_task_status(run: &mut RecentTask, status: TaskStatus) {
    let store = ArtifactStore::open(&run.metadata.target, run.metadata.id).unwrap();
    store.set_task_status(&mut run.metadata, status).unwrap();
}

pub(super) fn mark_recent_task_committed(run: &mut RecentTask) {
    mark_recent_task_committed_at(run, OffsetDateTime::UNIX_EPOCH);
}

pub(super) fn mark_recent_task_committed_at(run: &mut RecentTask, committed_at: OffsetDateTime) {
    run.metadata.git_commit = Some(TaskGitCommit {
        sha: "0000000000000000000000000000000000000000".to_owned(),
        subject: Some(run.metadata.title.clone()),
        branch: None,
        committed_at,
    });
    if let Ok(store) = ArtifactStore::open(&run.metadata.target, run.metadata.id) {
        store.replace_metadata(&run.metadata).unwrap();
    }
}

pub(super) fn mark_recent_task_pull_request(run: &mut RecentTask) {
    run.metadata.pull_request = Some(TaskPullRequest {
        url: "https://example.test/pull/1".to_owned(),
        number: 1,
        branch: "forgra/test".to_owned(),
        base_branch: Some("main".to_owned()),
        created_at: OffsetDateTime::UNIX_EPOCH,
    });
    if let Ok(store) = ArtifactStore::open(&run.metadata.target, run.metadata.id) {
        store.replace_metadata(&run.metadata).unwrap();
    }
}

pub(super) fn mark_recent_task_pr_created(run: &mut RecentTask) {
    mark_recent_task_pr_created_at(run, OffsetDateTime::UNIX_EPOCH);
}

pub(super) fn mark_recent_task_pr_created_at(run: &mut RecentTask, created_at: OffsetDateTime) {
    run.metadata.pull_request = Some(TaskPullRequest {
        url: "https://github.com/example/repo/pull/42".to_owned(),
        number: 42,
        branch: "forgra/task-delivery".to_owned(),
        base_branch: Some("main".to_owned()),
        created_at,
    });
    if let Ok(store) = ArtifactStore::open(&run.metadata.target, run.metadata.id) {
        store.replace_metadata(&run.metadata).unwrap();
    }
}

pub(super) fn insert_scheduler_task(
    app: &mut TuiApp,
    run: &RecentTask,
    phase: super::super::scheduler::ActiveTaskPhase,
) -> TaskKey {
    let task_key = app.allocate_task_key();
    let mut active = ActiveTask::queued(
        run.metadata.id,
        run.task_dir.clone(),
        run.metadata.workflow_id.clone(),
        None,
        None,
        HarnessTerminalSize::default(),
        true,
    );
    active.phase = phase;
    app.active_tasks.insert(task_key, active);
    task_key
}

pub(super) fn insert_scheduler_task_with_serial_predecessors(
    app: &mut TuiApp,
    run: &RecentTask,
    phase: super::super::scheduler::ActiveTaskPhase,
    serial_predecessors: impl IntoIterator<Item = uuid::Uuid>,
) -> TaskKey {
    let task_key = insert_scheduler_task(app, run, phase);
    app.active_tasks
        .get_mut(&task_key)
        .unwrap()
        .serial_predecessors = serial_predecessors.into_iter().collect();
    task_key
}

pub(super) fn write_resume_manifest(run: &RecentTask) {
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default());
    super::super::scheduler::write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();
}

pub(super) fn write_resume_manifest_with_serial_predecessors(
    run: &RecentTask,
    serial_predecessors: impl IntoIterator<Item = uuid::Uuid>,
) {
    let manifest =
        super::super::scheduler::TuiLaunchManifest::resume_workflow(TaskOptions::default())
            .with_serial_predecessors(serial_predecessors);
    super::super::scheduler::write_tui_launch_manifest(&run.task_dir, &manifest).unwrap();
}

pub(super) fn assert_truncated_task_title(run: &RecentTask, hidden_tail: &str) {
    let title = task_display_name(run);
    assert!(title.ends_with('…'), "{title}");
    assert_eq!(UnicodeWidthStr::width(title.as_str()), 60);
    assert!(!title.contains(hidden_tail), "{title}");
    assert!(task_full_title(run).contains(hidden_tail));
}

pub(super) fn reworkable_tests_blocked_task(root: &Utf8Path) -> RecentTask {
    use crate::workflows::types::{
        ImplementationResult, PermissionPosture, RunTestsResult, Step, ToolSpec,
    };

    let implement = Step::harness::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        Vec::new(),
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap();
    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests {
            commands: Vec::new(),
        },
        vec!["implement".to_owned()],
        StepMode::ReadOnly,
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement, tests]).unwrap();
    let mut metadata = TaskMetadata::new(
        "tests blocked",
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "tests blocked".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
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
        },
        StepTaskMetadata {
            id: "tests".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::ReadOnly,
            status: StepStatus::Blocked,
            pending_question: None,
            attempts: 2,
            worktree: None,
            artifact: Some("artifacts/tests.json".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: Some("workflow tests failed".to_owned()),
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store
        .write_artifact(
            "implement",
            &serde_json::json!({
                "summary": "Implementation completed.",
                "validation_summary": "not run",
                "changed_files": [],
                "file_line_stats": null,
                "patch_artifact": null
            }),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_artifact(
            "tests",
            &serde_json::json!({
                "passed": false,
                "summary": "workflow tests failed",
                "commands": [{
                    "command": ["cargo", "fmt", "--check"],
                    "status_code": 1,
                    "success": false,
                    "stdout": "fmt stdout",
                    "stderr": "fmt stderr"
                }]
            }),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_question(
            "tests",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "tests",
                "question": "workflow tests failed",
                "presentation": {"kind": "checkpoint", "step": "tests"},
                "options": [],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    }
}

pub(super) fn reworkable_review_blocked_task(root: &Utf8Path) -> RecentTask {
    use crate::workflows::types::{ImplementationResult, PermissionPosture, ReviewResultV3, Step};

    let implement = Step::harness::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        Vec::new(),
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap();
    let review = Step::harness::<ReviewResultV3>(
        "review",
        HarnessKind::FakeAntigravity,
        "review",
        vec!["implement".to_owned()],
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap();
    let graph = WorkflowGraph::new(vec![implement, review]).unwrap();
    let mut metadata = TaskMetadata::new(
        "review blocked",
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "review blocked".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![
        StepTaskMetadata {
            id: "implement".to_owned(),
            harness: Some(HarnessKind::FakeCodex),
            mode: StepMode::Mutating,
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
        },
        StepTaskMetadata {
            id: "review".to_owned(),
            harness: Some(HarnessKind::FakeAntigravity),
            mode: StepMode::ReadOnly,
            status: StepStatus::Blocked,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/review.json".to_owned()),
            patch: None,
            auxiliary_artifacts: Vec::new(),
            warnings: Vec::new(),
            latest_harness_invocation: None,
            usage: crate::artifacts::StepUsageMetrics::default(),
            request_usage: Vec::new(),
            eta_threshold_reached: false,
            explanation_usage: Vec::new(),
            retry_state: Default::default(),
            error: Some("review blocked the workflow".to_owned()),
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store
        .write_artifact(
            "implement",
            &serde_json::json!({
                "summary": "Implementation completed.",
                "validation_summary": "not run",
                "changed_files": [],
                "file_line_stats": null,
                "patch_artifact": null
            }),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_artifact(
            "review",
            &serde_json::json!({"blockers": [{"impact":"high","issue":"README.md:1 describes the blocked behavior"}]}),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_question(
            "review",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "review",
                "question": "review blocked the workflow",
                "presentation": {"kind": "review_approval", "review_step": "review"},
                "options": [],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata: store.read_metadata().unwrap(),
    }
}

pub(super) fn stale_head_blocked_task(root: &Utf8Path) -> RecentTask {
    let mut run = reworkable_review_blocked_task(root);
    run.metadata.workflow_id = "stale head blocked".to_owned();
    run.metadata.title = "stale head blocked".to_owned();
    run.metadata.prompt = "stale head blocked".to_owned();
    run.metadata.update_step("review", |step| {
        step.error = Some(
            "target HEAD changed from old to new during lifecycle worktree refresh conflict resolution; retry limit exceeded"
                .to_owned(),
        );
        step.retry_state.lifecycle_refresh_stale_head_retries_used = 1;
    })
    .unwrap();
    let store = ArtifactStore::open(&run.metadata.target, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    store.remove_question("review").unwrap();
    run.metadata = store.read_metadata().unwrap();
    run
}

pub(super) fn lifecycle_refresh_scope_blocked_task(root: &Utf8Path) -> RecentTask {
    let mut run = reworkable_tests_blocked_task(root);
    run.metadata.workflow_id = "lifecycle refresh scope blocked".to_owned();
    run.metadata.title = "lifecycle refresh scope blocked".to_owned();
    run.metadata.prompt = "lifecycle refresh scope blocked".to_owned();
    run.metadata
        .update_step("implement", |step| {
            step.patch = Some("patches/implement.patch".to_owned());
        })
        .unwrap();
    run.metadata
        .update_step("tests", |step| {
            step.error =
                Some("workflow lifecycle refresh patch replay failed: stray.txt".to_owned());
        })
        .unwrap();
    let store = ArtifactStore::open(&run.metadata.target, run.metadata.id).unwrap();
    store.replace_metadata(&run.metadata).unwrap();
    store
        .write_patch_artifacts("implement", "diff --git a/README.md b/README.md\n")
        .unwrap();
    store.remove_question("tests").unwrap();
    run.metadata = store.read_metadata().unwrap();
    run
}

pub(super) fn live_answer_channel_closed_blocked_task(root: &Utf8Path) -> RecentTask {
    let plan = Step::harness_markdown(
        "plan",
        HarnessKind::FakeCodex,
        "plan",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan);
    let graph = WorkflowGraph::new(vec![plan.clone()]).unwrap();
    let mut metadata = TaskMetadata::new(
        "live answer closed blocked",
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "live answer closed blocked".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![StepTaskMetadata {
        status: StepStatus::Blocked,
        pending_question: None,
        attempts: 1,
        error: Some("live harness answer channel closed".to_owned()),
        ..StepTaskMetadata::pending(&plan)
    }];
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store
        .write_question(
            "plan",
            &serde_json::json!({
                "task_id": metadata.id,
                "step_id": "plan",
                "question": "Behavior?",
                "presentation": {"kind": "question"},
                "options": [],
                "output_schema": {"type": "object"}
            }),
        )
        .unwrap();
    store
        .append_step_user_answer(
            "plan",
            "Behavior?",
            serde_json::json!({"answer": "Behavior-preserving"}),
        )
        .unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata,
    }
}

pub(super) fn reworkable_git_conflict_blocked_task(root: &Utf8Path) -> RecentTask {
    use crate::workflows::types::{CommitMessage, RunTestsResult, Step, ToolSpec};

    let tests = Step::tool::<RunTestsResult>(
        "tests",
        ToolSpec::RunTests {
            commands: Vec::new(),
        },
        Vec::new(),
        StepMode::ReadOnly,
    )
    .unwrap();
    let mut git = Step::tool::<CommitMessage>(
        "git",
        ToolSpec::Git {
            tests_step: "tests".to_owned(),
            commands: Vec::new(),
        },
        vec!["tests".to_owned()],
        StepMode::Mutating,
    )
    .unwrap();
    git.prompt_catalog_id = "workflow.plan_implement_review.git".to_owned();
    let graph = WorkflowGraph::new(vec![tests, git]).unwrap();
    let mut metadata = TaskMetadata::new(
        "git conflict blocked",
        root.to_path_buf(),
        Some(WorkflowInput {
            user_prompt: "git conflict blocked".to_owned(),
            target: root.to_path_buf(),
            input: None,
            image_attachments: Vec::new(),
        }),
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Blocked;
    metadata.set_test_graph(graph);
    metadata.steps = vec![
        StepTaskMetadata {
            id: "tests".to_owned(),
            harness: None,
            mode: StepMode::ReadOnly,
            status: StepStatus::Completed,
            pending_question: None,
            attempts: 1,
            worktree: None,
            artifact: Some("artifacts/tests.json".to_owned()),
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
            harness: None,
            mode: StepMode::Mutating,
            status: StepStatus::Blocked,
            pending_question: None,
            attempts: 1,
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
            error: Some("conflict-resolution harness reported unresolved conflicts".to_owned()),
            accumulated_elapsed_ms: 0,
            started_at: None,
            completed_at: None,
        },
    ];
    record_test_step_executions(&mut metadata);
    let store = ArtifactStore::create(root, &metadata).unwrap();
    store
        .write_artifact(
            "tests",
            &serde_json::json!({
                "passed": true,
                "summary": "tests passed",
                "commands": []
            }),
            &serde_json::json!({"type": "object"}),
        )
        .unwrap();
    store
        .write_execution_patch_file(
            "git",
            "original.patch",
            "diff --git a/README.md b/README.md\n",
        )
        .unwrap();
    let conflict_path = store
        .write_step_auxiliary_json_artifact(
            "git",
            "conflict_resolution_output.json",
            &serde_json::json!({
            "resolved": false,
            "summary": "still conflicted"
            }),
        )
        .unwrap();
    let mut metadata = store.read_metadata().unwrap();
    metadata
        .ensure_step_auxiliary_artifact(
            "git",
            "conflict_resolution_output.json",
            conflict_path,
            StepAuxiliaryArtifactKind::Output,
        )
        .unwrap();
    store.replace_metadata(&metadata).unwrap();
    RecentTask {
        task_dir: store.root().to_path_buf(),
        metadata,
    }
}

pub(super) fn set_dashboard_card_sort_times(
    run: &mut RecentTask,
    first_step_started_at: Option<OffsetDateTime>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
) {
    run.metadata.created_at = created_at;
    run.metadata.updated_at = updated_at;
    if let Some(step) = run.metadata.steps.first_mut() {
        step.started_at = first_step_started_at;
    }
}

pub(super) fn set_dashboard_card_completion_time(
    run: &mut RecentTask,
    completed_at: OffsetDateTime,
) {
    for step in &mut run.metadata.steps {
        step.completed_at = Some(completed_at);
    }
    for execution in &mut run.metadata.step_executions {
        execution.completed_at = Some(completed_at);
    }
}

pub(super) fn completed_dashboard_session(
    root: &Utf8Path,
    title: &str,
    started_at: OffsetDateTime,
    completed_at: OffsetDateTime,
) -> InteractiveSessionRecord {
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        title.to_owned(),
        root.to_path_buf(),
        None,
        Vec::new(),
        Vec::new(),
        0,
    );
    record.status = InteractiveSessionStatus::Completed;
    record.created_at = started_at;
    record.started_at = started_at;
    record.updated_at = completed_at;
    record.completed_at = Some(completed_at);
    record
}

pub(super) fn dashboard_ask_conversation(
    root: &Utf8Path,
    task_id: uuid::Uuid,
    status: InteractiveSessionStatus,
    updated_at: OffsetDateTime,
) -> InteractiveSessionRecord {
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "Ask conversation".to_owned(),
        root.to_path_buf(),
        None,
        Vec::new(),
        Vec::new(),
        0,
    );
    record.ask = Some(super::super::ask_chat::AskSession {
        key: super::super::ask_chat::AskKey {
            task: task_id,
            sequence: 1,
        },
        settings: HarnessOptions::default(),
        thread_id: None,
        first_turn: 0,
        launches: BTreeMap::new(),
        notices: BTreeMap::new(),
    });
    record.status = status;
    record.updated_at = updated_at;
    if status.is_terminal() {
        record.completed_at = Some(updated_at);
    }
    record
}

pub(super) fn push_dashboard_ask_reply(
    record: &mut InteractiveSessionRecord,
    status: InteractiveSessionTurnStatus,
    completed_at: OffsetDateTime,
) {
    record.push_running_turn(None, None);
    let turn = record.turns.last_mut().unwrap();
    turn.status = status;
    turn.started_at = Some(completed_at);
    turn.completed_at = Some(completed_at);
    record.status = match status {
        InteractiveSessionTurnStatus::Completed => InteractiveSessionStatus::Completed,
        InteractiveSessionTurnStatus::Failed => InteractiveSessionStatus::Failed,
        InteractiveSessionTurnStatus::Killed => InteractiveSessionStatus::Killed,
        InteractiveSessionTurnStatus::Pending | InteractiveSessionTurnStatus::Running => {
            InteractiveSessionStatus::Running
        }
    };
    record.updated_at = completed_at;
    record.completed_at = status.is_terminal().then_some(completed_at);
}

pub(super) fn dashboard_card_ids_in_visual_order(
    app: &TuiApp,
    scope: TaskDetailHitScope,
) -> Vec<uuid::Uuid> {
    let mut cards = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardCard(TaskCardSelection::Recent(id))
                if hit.scope == scope =>
            {
                Some((hit.area.y, hit.area.x, id))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    cards.sort_by_key(|(y, x, _)| (*y, *x));
    cards.into_iter().map(|(_, _, id)| id).collect()
}

pub(super) fn dashboard_card_selections_in_visual_order(
    app: &TuiApp,
    scope: TaskDetailHitScope,
) -> Vec<TaskCardSelection> {
    let mut cards = app
        .layout
        .main_content_hits
        .iter()
        .filter_map(|hit| match hit.kind {
            MainContentHitKind::DashboardCard(selection) if hit.scope == scope => {
                Some((hit.area.y, hit.area.x, selection))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    cards.sort_by_key(|(y, x, _)| (*y, *x));
    cards
        .into_iter()
        .map(|(_, _, selection)| selection)
        .collect()
}

pub(super) fn dashboard_card_recent_ids(cards: &[DashboardCard]) -> Vec<uuid::Uuid> {
    cards
        .iter()
        .filter_map(|card| match card.selection {
            TaskCardSelection::Recent(id) => Some(id),
            TaskCardSelection::Active(_) => None,
            TaskCardSelection::Session(_) => None,
        })
        .collect()
}

pub(super) fn write_task_with_id(
    root: &Utf8Path,
    task_id: uuid::Uuid,
    workflow_id: &str,
    status: TaskStatus,
) {
    let mut metadata =
        TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.id = task_id;
    metadata.status = status;
    metadata.steps = vec![StepTaskMetadata {
        id: "step".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        pending_question: None,
        attempts: 1,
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
    let task_dir = task_root(root, task_id);
    fs::create_dir_all(&task_dir).unwrap();
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
}

pub(super) fn write_completed_task_with_final_patch(
    root: &Utf8Path,
    task_id: uuid::Uuid,
    workflow_id: &str,
) {
    write_task_with_id(root, task_id, workflow_id, TaskStatus::Completed);
    fs::write(task_root(root, task_id).join("final.patch"), "diff").unwrap();
}

pub(super) fn write_running_step_task(root: &Utf8Path, task_id: uuid::Uuid, workflow_id: &str) {
    let mut metadata =
        TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.id = task_id;
    metadata.status = TaskStatus::Running;
    metadata.steps = vec![StepTaskMetadata {
        id: "step".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::ReadOnly,
        status: StepStatus::Running,
        pending_question: None,
        attempts: 1,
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
    let task_dir = task_root(root, task_id);
    fs::create_dir_all(&task_dir).unwrap();
    write_json(task_metadata_path(&task_dir), &metadata).unwrap();
}

pub(super) fn doctor_report(tool_available: bool, harness_available: bool) -> DoctorReport {
    DoctorReport {
        tools: vec![ToolCheck {
            name: "tool".to_owned(),
            path: tool_available.then(|| "tool-path".to_owned()),
            available: tool_available,
            version: tool_available.then(|| "tool 1.0".to_owned()),
        }],
        harnesses: vec![HarnessCapability {
            name: "harness".to_owned(),
            path: harness_available.then(|| "harness-path".to_owned()),
            available: harness_available,
            version: harness_available.then(|| "harness 1.0".to_owned()),
            auth: "test auth".to_owned(),
            adapter: "test adapter".to_owned(),
        }],
        config_trust_warnings: Vec::new(),
        recent_crashes: Vec::new(),
    }
}

pub(super) fn onboarding_harness_report(codex: bool, antigravity: bool) -> DoctorReport {
    let mut report = onboarding_doctor_report(HarnessKind::Codex, codex);
    report
        .harnesses
        .extend(onboarding_doctor_report(HarnessKind::Antigravity, antigravity).harnesses);
    report
}
