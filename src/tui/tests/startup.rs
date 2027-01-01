use super::*;

#[test]
fn checkout_gate_startup_preserves_running_rework_before_interruption() {
    let (_temp, root) = temp_git_root();
    let mut task = queued_recent_task(&root, "rework", OffsetDateTime::UNIX_EPOCH);
    task.metadata.status = TaskStatus::Running;
    write_json(task_metadata_path(&task.task_dir), &task.metadata).unwrap();
    write_task_delivery_queue_item(&root, task.metadata.id, QueueItemStatus::Reworked);
    assert_eq!(recover_running_tasks_on_startup(&root).unwrap(), 1);
    assert!(
        crate::checkout_gate::live_owner_ids(&root, &root)
            .unwrap()
            .contains(&task.metadata.id)
    );
}

#[test]
fn startup_interruption_appends_to_legacy_classification_transcript_without_new_file() {
    use crate::artifacts::{
        AuxiliaryTranscript, ClassificationFilename, TranscriptRequest, TranscriptStatus,
    };
    let (_temp, root) = temp_git_root();
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Running;
    metadata.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
    let legacy = TranscriptRequest::Classification {
        invocation: 2,
        filename: ClassificationFilename::LegacyTranscript,
    };
    metadata.step_executions[0]
        .transcripts
        .push(AuxiliaryTranscript {
            request: legacy,
            status: TranscriptStatus::Running,
        });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let execution = &metadata.step_executions[0];
    store
        .append_auxiliary_event(
            execution,
            legacy,
            &TranscriptEvent::agent("Legacy activity\n"),
        )
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    assert_eq!(recover_running_tasks_on_startup(&root).unwrap(), 1);
    let recovered = store.read_metadata().unwrap();
    assert_eq!(recovered.status, TaskStatus::Stopped);
    assert_eq!(
        recovered.step_executions[0].transcripts[0].status,
        TranscriptStatus::Interrupted
    );
    let execution_root = store
        .root()
        .join(&metadata.step_executions[0].execution_dir);
    assert!(!execution_root.join("classification.md").exists());
    let source = fs::read_to_string(execution_root.join("classification-transcript.md")).unwrap();
    let text = crate::artifacts::visible_transcript_text(&source);
    assert!(text.contains("Legacy activity"), "{text}");
    assert!(text.contains("Classification interrupted."), "{text}");
}

#[test]
fn startup_interruption_marks_running_labeling_transcript_interrupted() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_git_root();
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );
    metadata.status = TaskStatus::Running;
    metadata.record_step_execution_start("plan", 1, OffsetDateTime::now_utc());
    let labeling = TranscriptRequest::labeling(2);
    metadata.step_executions[0]
        .transcripts
        .push(AuxiliaryTranscript {
            request: labeling,
            status: TranscriptStatus::Running,
        });
    let store = ArtifactStore::create(&root, &metadata).unwrap();
    let execution = &metadata.step_executions[0];
    store
        .append_auxiliary_event(
            execution,
            labeling,
            &TranscriptEvent::agent("Label task from plan.md\n"),
        )
        .unwrap();
    store.replace_metadata(&metadata).unwrap();

    assert_eq!(recover_running_tasks_on_startup(&root).unwrap(), 1);
    let recovered = store.read_metadata().unwrap();
    assert_eq!(recovered.status, TaskStatus::Stopped);
    assert_eq!(
        recovered.step_executions[0].transcripts[0].status,
        TranscriptStatus::Interrupted
    );
    let execution_root = store
        .root()
        .join(&metadata.step_executions[0].execution_dir);
    let source = fs::read_to_string(execution_root.join("labeling.md")).unwrap();
    let text = crate::artifacts::visible_transcript_text(&source);
    assert!(text.contains("Label task from plan.md"), "{text}");
    assert!(text.contains("Labeling interrupted."), "{text}");
}

#[test]
fn onboarding_project_tests_render_explicit_harness_status() {
    let (_temp, root) = temp_root();
    let mut app = TuiApp::new(root).unwrap();
    {
        let onboarding = app.onboarding.as_mut().unwrap();
        onboarding.step = OnboardingStep::Tests;
        onboarding.primary_harness = Some(HarnessKind::Codex);
        onboarding.detection_pending = true;
        onboarding.detection_result = ProjectDetectionResult {
            project_type_label: "Rust".to_owned(),
            commands: vec![vec!["cargo".to_owned(), "test".to_owned()]],
            source: "local Cargo.toml heuristic".to_owned(),
            rationale: "Cargo manifest detected.".to_owned(),
            environment_setup: None,
        };
        onboarding.test_commands = onboarding.detection_result.commands.clone();
    }

    let pending_buffer = render_to_buffer(&mut app, 120, 30);
    let pending_text = buffer_to_text(&pending_buffer);
    let defaults_row = row_containing(&pending_buffer, "asking Codex for better test commands...")
        .map(|row| buffer_row_text(&pending_buffer, row, 0, pending_buffer.area.width))
        .expect("pending defaults row");
    assert!(defaults_row.contains("Defaults"), "{defaults_row}");
    assert!(
        defaults_row.contains("asking Codex for better test commands..."),
        "{defaults_row}"
    );
    assert!(
        row_contains_running_status_icon(&defaults_row, app.icon_mode),
        "{pending_text}"
    );
    assert!(pending_text.contains("Source"), "{pending_text}");
    assert!(
        pending_text.contains("local Cargo.toml heuristic"),
        "{pending_text}"
    );
    assert!(
        pending_text.contains("Cargo manifest detected."),
        "{pending_text}"
    );
    assert!(pending_text.contains("Test Commands"), "{pending_text}");
    assert!(pending_text.contains("cargo test"), "{pending_text}");
    assert!(pending_text.contains("[S Stop]"), "{pending_text}");

    app.onboarding.as_mut().unwrap().detection_pending = false;

    let ready_text = render_to_text(&mut app, 120, 30);
    assert!(ready_text.contains("Defaults  ready"), "{ready_text}");
    assert!(
        ready_text.contains("local Cargo.toml heuristic"),
        "{ready_text}"
    );
}

#[test]
fn non_git_startup_warning_states_workflows_require_git_target() {
    let (_temp, root) = temp_root();
    let app = TuiApp::new(root).unwrap();
    let warning = app.git_warning.as_deref().unwrap_or_default();
    assert!(
        warning.contains("Workflows require a git target"),
        "{warning}"
    );
    assert!(
        warning.contains("interactive chats can still run"),
        "{warning}"
    );
    assert!(
        !warning.contains("Read-only workflows can run"),
        "{warning}"
    );
}
