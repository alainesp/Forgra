use camino::Utf8PathBuf;
use serde_json::json;

use crate::test_support::temp_utf8_dir;
use crate::workflows::types::{GateResult, Step};

use super::*;

fn read_only_plan_step() -> Step {
    Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap()
}

#[test]
fn task_transcript_format_requires_readable_v3() {
    let (_temp, target) = temp_utf8_dir();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let mut value = serde_json::to_value(&metadata).unwrap();

    assert_eq!(metadata.transcript_format, TaskTranscriptFormat::ReadableV3);
    assert_eq!(value["transcript_format"], json!("readable_v3"));

    value.as_object_mut().unwrap().remove("transcript_format");
    assert!(serde_json::from_value::<TaskMetadata>(value.clone()).is_err());
    value["transcript_format"] = json!("legacy_v2");
    assert!(serde_json::from_value::<TaskMetadata>(value).is_err());
}

#[test]
fn step_task_metadata_transitions_keep_state_updates_together() {
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::Mutating,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::WorkspaceWrite,
    )
    .unwrap();
    let mut metadata = StepTaskMetadata::pending(&step);

    metadata.mark_running(Some(Utf8PathBuf::from("worktree")));
    assert_eq!(metadata.status, StepStatus::Running);
    assert_eq!(metadata.attempts, 1);
    assert_eq!(
        metadata.worktree.as_ref().map(|path| path.as_str()),
        Some("worktree")
    );
    assert!(metadata.error.is_none());
    let started_at = metadata.started_at;
    assert!(started_at.is_some());
    assert!(metadata.completed_at.is_none());

    metadata.retry_state.process_retries_used = 1;
    metadata.record_attempt();
    assert_eq!(metadata.attempts, 2);

    metadata.mark_completed("artifacts/plan.json".to_owned());
    metadata.patch = Some("patches/plan.patch".to_owned());
    metadata.auxiliary_artifacts.push(StepAuxiliaryArtifact {
        label: "plan transcript".to_owned(),
        path: "artifacts/plan-transcript.md".to_owned(),
        kind: StepAuxiliaryArtifactKind::Transcript,
    });
    assert_eq!(metadata.status, StepStatus::Completed);
    assert_eq!(metadata.artifact.as_deref(), Some("artifacts/plan.json"));
    assert!(metadata.error.is_none());
    assert_eq!(metadata.started_at, started_at);
    assert!(metadata.completed_at.is_some());

    metadata.reset_for_retry();
    assert_eq!(metadata.status, StepStatus::Pending);
    assert_eq!(metadata.attempts, 2);
    assert_eq!(
        metadata.worktree.as_ref().map(|path| path.as_str()),
        Some("worktree")
    );
    assert!(metadata.artifact.is_none());
    assert!(metadata.patch.is_none());
    assert_eq!(metadata.auxiliary_artifacts.len(), 1);
    assert!(metadata.error.is_none());
    assert!(metadata.started_at.is_none());
    assert!(metadata.completed_at.is_none());
    assert_eq!(metadata.retry_state.process_retries_used, 1);

    metadata.mark_failed("bad output".to_owned());
    assert_eq!(metadata.status, StepStatus::Failed);
    assert_eq!(metadata.error.as_deref(), Some("bad output"));
    assert!(metadata.completed_at.is_some());
}

#[test]
fn step_task_metadata_reset_preserves_completed_attempt_elapsed_time() {
    let step = read_only_plan_step();
    let mut metadata = StepTaskMetadata::pending(&step);
    let first_start = OffsetDateTime::UNIX_EPOCH;
    let first_end = first_start + time::Duration::seconds(10);

    metadata.mark_running(None);
    metadata.started_at = Some(first_start);
    metadata.mark_completed("artifacts/plan.json".to_owned());
    metadata.patch = Some("patches/plan.patch".to_owned());
    metadata.completed_at = Some(first_end);

    metadata.reset_for_retry();

    assert_eq!(metadata.status, StepStatus::Pending);
    assert_eq!(metadata.accumulated_elapsed_ms, 10_000);
    assert_eq!(metadata.total_elapsed_ms(first_end), 10_000);
    assert!(metadata.artifact.is_none());
    assert!(metadata.patch.is_none());
    assert!(metadata.started_at.is_none());
    assert!(metadata.completed_at.is_none());

    let second_start = first_end + time::Duration::seconds(5);
    let second_end = second_start + time::Duration::seconds(4);
    metadata.mark_running(None);
    metadata.started_at = Some(second_start);
    metadata.mark_completed("artifacts/plan.json".to_owned());
    metadata.completed_at = Some(second_end);

    assert_eq!(metadata.accumulated_elapsed_ms, 10_000);
    assert_eq!(metadata.total_elapsed_ms(second_end), 14_000);
}

#[test]
fn step_task_metadata_running_transition_preserves_failed_attempt_elapsed_time() {
    let step = read_only_plan_step();
    let mut metadata = StepTaskMetadata::pending(&step);
    let failed_start = OffsetDateTime::UNIX_EPOCH;
    let failed_end = failed_start + time::Duration::seconds(7);

    metadata.mark_running(None);
    metadata.started_at = Some(failed_start);
    metadata.mark_failed("bad output".to_owned());
    metadata.completed_at = Some(failed_end);

    metadata.mark_running(None);

    assert_eq!(metadata.status, StepStatus::Running);
    assert_eq!(metadata.attempts, 2);
    assert_eq!(metadata.accumulated_elapsed_ms, 7_000);
    assert!(metadata.error.is_none());
    assert!(metadata.completed_at.is_none());
}

#[test]
fn pending_step_omits_optional_fields_but_requires_recovery_state() {
    let value = serde_json::to_value(StepTaskMetadata::pending(&read_only_plan_step())).unwrap();
    for field in [
        "eta_threshold_reached",
        "retry_state",
        "accumulated_elapsed_ms",
    ] {
        let mut partial = value.clone();
        partial.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<StepTaskMetadata>(partial).is_err(),
            "{field}"
        );
    }
    let parsed: StepTaskMetadata = serde_json::from_value(value).unwrap();

    assert!(parsed.started_at.is_none());
    assert!(parsed.completed_at.is_none());
    assert_eq!(parsed.accumulated_elapsed_ms, 0);
    assert!(parsed.auxiliary_artifacts.is_empty());
    assert!(parsed.warnings.is_empty());
    assert!(parsed.latest_harness_invocation.is_none());
    assert!(parsed.usage.is_empty());
    assert!(parsed.request_usage.is_empty());
    assert_eq!(parsed.retry_state, StepRetryState::default());
}

#[test]
fn step_retry_state_requires_all_counters() {
    assert!(
        serde_json::from_value::<StepRetryState>(json!({
            "process_retries_used": 2
        }))
        .is_err()
    );

    let step = read_only_plan_step();
    let mut pending = StepTaskMetadata::pending(&step);
    pending.retry_state.structured_repair_retries_used = 1;
    let value = serde_json::to_value(&pending).unwrap();
    assert_eq!(
        value["retry_state"],
        json!({
            "process_retries_used": 0,
            "structured_repair_retries_used": 1,
            "lifecycle_refresh_stale_head_retries_used": 0,
            "implement_preflight_stale_head_retries_used": 0,
            "git_patch_replay_stale_head_retries_used": 0
        })
    );
}

#[test]
fn rejects_historical_timing_records() {
    assert!(
        serde_json::from_value::<StepExecutionRecord>(json!({
            "sequence":3, "step_id":"checks", "attempt":1, "execution_dir":"03-checks",
            "started_at": OffsetDateTime::UNIX_EPOCH,
            "check_batches":[{"execution_ms":7,"commands":[]}]
        }))
        .is_err()
    );
}

#[test]
fn step_execution_record_rejects_missing_execution_directory() {
    let parsed = serde_json::from_value::<StepExecutionRecord>(json!({
        "sequence": 3,
        "step_id": "review",
        "attempt": 1,
        "started_at": OffsetDateTime::UNIX_EPOCH,
        "completed_at": OffsetDateTime::UNIX_EPOCH
    }));

    let error = parsed.unwrap_err();
    assert!(error.to_string().contains("execution_dir"), "{error}");
}

#[test]
fn step_usage_metrics_serialize_sparsely() {
    let sparse_usage: StepUsageMetrics = serde_json::from_value(json!({
        "tool_calls": 1,
        "context_window_compactions": 2,
        "tokens_read": 100
    }))
    .unwrap();
    assert_eq!(sparse_usage.context_window_compactions, 2);
    assert_eq!(sparse_usage.tokens_read, 100);
    assert_eq!(sparse_usage.tokens_cache_written, 0);

    let step = read_only_plan_step();
    let pending = StepTaskMetadata::pending(&step);
    let value = serde_json::to_value(&pending).unwrap();
    assert!(value.get("usage").is_none());
    assert!(value.get("warnings").is_none());

    let mut populated = pending;
    populated.usage = StepUsageMetrics {
        tool_calls: 2,
        context_window_compactions: 0,
        tokens_read: 100,
        tokens_written: 25,
        tokens_cached: 10,
        tokens_cache_written: 0,
    };
    let value = serde_json::to_value(&populated).unwrap();
    assert_eq!(
        value["usage"],
        json!({
            "tool_calls": 2,
            "tokens_read": 100,
            "tokens_written": 25,
            "tokens_cached": 10
        })
    );
}

#[test]
fn harness_invocation_usage_round_trips_sparse_fields() {
    let sparse: HarnessInvocationAudit = serde_json::from_value(json!({
        "step_id": "plan",
        "invocation_index": 1,
        "attempt": 1,
        "harness": "fake_codex",
        "mode": "read_only",
        "cwd": ".",
        "started_at": OffsetDateTime::UNIX_EPOCH,
        "status": "completed"
    }))
    .unwrap();
    assert!(sparse.usage.is_empty());
    assert!(sparse.request_usage.is_empty());

    let mut populated = sparse;
    populated.usage = StepUsageMetrics {
        tool_calls: 1,
        context_window_compactions: 1,
        tokens_read: 10,
        tokens_written: 5,
        tokens_cached: 0,
        tokens_cache_written: 0,
    };
    let value = serde_json::to_value(&populated).unwrap();
    assert_eq!(
        value["usage"],
        json!({
            "tool_calls": 1,
            "context_window_compactions": 1,
            "tokens_read": 10,
            "tokens_written": 5
        })
    );

    populated.request_usage.push(RequestUsageRecord {
        thread_id: Some("thread-1".to_owned()),
        turn_id: Some("turn-1".to_owned()),
        input_tokens: 10,
        output_tokens: 5,
        cached_input_tokens: 2,
        cache_write_input_tokens: Some(1),
        model: Some("gpt-6-astra".to_owned()),
        service_tier: Some("priority".to_owned()),
        cumulative_watermark: Some(RequestUsageWatermark {
            input_tokens: 10,
            output_tokens: 5,
            cached_input_tokens: 2,
            cache_write_input_tokens: Some(1),
        }),
        incomplete_reasons: Vec::new(),
        provider: Some("openai".into()),
        cache_write_12h_tokens: Some(1),
        ..Default::default()
    });
    let value = serde_json::to_value(&populated).unwrap();
    assert_eq!(value["request_usage"][0]["model"], json!("gpt-6-astra"));
    let round_trip: HarnessInvocationAudit = serde_json::from_value(value).unwrap();
    assert_eq!(round_trip.request_usage, populated.request_usage);
}

#[test]
fn step_task_metadata_skipped_freezes_only_started_steps() {
    let step = read_only_plan_step();
    let mut pending = StepTaskMetadata::pending(&step);
    pending.mark_skipped();
    assert!(pending.started_at.is_none());
    assert!(pending.completed_at.is_none());

    let mut started = StepTaskMetadata::pending(&step);
    started.mark_running(None);
    started.mark_skipped();
    assert!(started.started_at.is_some());
    assert!(started.completed_at.is_some());
}

#[test]
fn rejects_unknown_step_metadata_fields() {
    let mut step = serde_json::to_value(StepTaskMetadata::pending(&read_only_plan_step())).unwrap();
    step["agent"] = json!("fake_opencode");
    assert!(serde_json::from_value::<StepTaskMetadata>(step.clone()).is_err());
    step.as_object_mut().unwrap().remove("harness");
    assert!(serde_json::from_value::<StepTaskMetadata>(step).is_err());
}

#[test]
fn step_task_metadata_records_harness_only_for_harness_steps() {
    let harness_step = read_only_plan_step();
    let tool_step = Step::tool::<GateResult>(
        "gate",
        crate::workflows::types::ToolSpec::Gate {
            artifact: "plan".to_owned(),
        },
        vec!["plan".to_owned()],
        crate::workflows::types::StepMode::ReadOnly,
    )
    .unwrap();

    assert_eq!(
        StepTaskMetadata::pending(&harness_step).harness,
        Some(HarnessKind::FakeCodex)
    );
    assert_eq!(StepTaskMetadata::pending(&tool_step).harness, None);
}

#[test]
fn task_metadata_step_updates_touch_parent_metadata() {
    let step = read_only_plan_step();
    let target = Utf8PathBuf::from("repo");
    let mut metadata = TaskMetadata::new("test", target, None, TaskKind::Workflow, 1);
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    metadata.updated_at = OffsetDateTime::UNIX_EPOCH;

    metadata
        .update_step("plan", |step| {
            step.mark_completed("artifacts/plan.json".to_owned());
        })
        .unwrap();

    assert!(metadata.updated_at > OffsetDateTime::UNIX_EPOCH);
    assert_eq!(
        metadata
            .step("plan")
            .and_then(|step| step.artifact.as_deref()),
        Some("artifacts/plan.json")
    );
    let updated_at = metadata.updated_at;
    let error = metadata
        .update_step("missing", |_| panic!("unexpected step"))
        .unwrap_err();
    assert!(error.to_string().contains("missing"), "{error}");
    assert_eq!(metadata.updated_at, updated_at);
}

#[test]
fn task_metadata_requires_serial_but_allows_omitted_labels() {
    let target = Utf8PathBuf::from("repo");
    let metadata = TaskMetadata::new("test", target, None, TaskKind::Workflow, 1);
    let mut value = serde_json::to_value(&metadata).unwrap();

    assert_eq!(value["serial"], json!(false));
    let parsed: TaskMetadata = serde_json::from_value(value.clone()).unwrap();
    assert!(!parsed.serial);
    assert!(parsed.labels.is_empty());
    value.as_object_mut().unwrap().remove("serial");
    assert!(serde_json::from_value::<TaskMetadata>(value).is_err());
}

#[test]
fn task_metadata_subtasks_default_and_round_trip() {
    let parent_id = Uuid::new_v4();
    let child_id = Uuid::new_v4();
    let previous_sibling_id = Uuid::new_v4();
    let mut value = json!({
        "task_id": parent_id,
        "storage_layout":"execution_v1","transcript_format":"readable_v3",
        "title": "Parent task",
        "prompt": "Parent task",
        "workflow_id": "test",
        "target": "repo",
        "kind": { "kind": "workflow" },
        "status": "backlog",
        "created_at": OffsetDateTime::UNIX_EPOCH,
        "updated_at": OffsetDateTime::UNIX_EPOCH,
        "jobs": 1,
        "serial": false,
        "steps": [],
        "step_executions": []
    });

    let parsed_without_subtasks: TaskMetadata = serde_json::from_value(value.clone()).unwrap();
    assert!(parsed_without_subtasks.subtasks.is_none());
    assert!(parsed_without_subtasks.parent_subtask.is_none());

    value["kind"] = json!({ "kind": "subtask_group", "title": "parent task" });
    value["subtasks"] = json!({
        "children": [{
            "task_id": child_id,
            "index": 1,
            "title": "child task"
        }]
    });
    value["parent_subtask"] = json!({
        "parent_task_id": parent_id,
        "index": 1,
        "total": 1,
        "title": "child task",
        "previous_sibling_task_id": previous_sibling_id
    });
    let parsed: TaskMetadata = serde_json::from_value(value).unwrap();

    assert_eq!(
        parsed.subtasks.as_ref().unwrap().children[0].task_id,
        child_id
    );
    assert_eq!(
        parsed.parent_subtask.as_ref().unwrap().parent_task_id,
        parent_id
    );
    assert_eq!(
        parsed.parent_subtask.as_ref().unwrap().previous_sibling_id,
        Some(previous_sibling_id)
    );
    let serialized = serde_json::to_value(&parsed).unwrap();
    assert_eq!(
        serialized["subtasks"]["children"][0]["task_id"],
        json!(child_id)
    );
    assert_eq!(
        serialized["parent_subtask"]["parent_task_id"],
        json!(parent_id)
    );
    assert_eq!(serialized["subtasks"]["children"][0]["index"], json!(1));
    assert!(
        serialized["parent_subtask"]
            .get("previous_sibling_id")
            .is_none()
    );
    assert_eq!(
        serialized["parent_subtask"]["previous_sibling_task_id"],
        json!(previous_sibling_id)
    );
}

#[test]
fn task_status_predicates_cover_lifecycle_checks() {
    for status in [
        TaskStatus::Backlog,
        TaskStatus::Queued,
        TaskStatus::Running,
        TaskStatus::WaitingForDependencies,
        TaskStatus::WaitingForUser,
        TaskStatus::Blocked,
        TaskStatus::Stopped,
        TaskStatus::Failed,
        TaskStatus::CompletedPendingDelivery,
        TaskStatus::Completed,
    ] {
        assert_eq!(status.is_running(), status == TaskStatus::Running);
        assert_eq!(
            status.is_resumable(),
            matches!(
                status,
                TaskStatus::Stopped
                    | TaskStatus::Failed
                    | TaskStatus::WaitingForUser
                    | TaskStatus::WaitingForDependencies
            )
        );
    }
}

#[test]
fn classification_transcript_requests_default_to_legacy_and_round_trip_current_filename() {
    let legacy_value = json!({"classification": {"invocation": 3}});
    let legacy: TranscriptRequest = serde_json::from_value(legacy_value.clone()).unwrap();
    assert_eq!(legacy.filename(), "classification-transcript.md");
    assert_eq!(serde_json::to_value(legacy).unwrap(), legacy_value);

    let explicit_legacy: TranscriptRequest = serde_json::from_value(
        json!({"classification": {"invocation": 3, "filename": "legacy_transcript"}}),
    )
    .unwrap();
    assert_eq!(explicit_legacy, legacy);
    assert_eq!(serde_json::to_value(explicit_legacy).unwrap(), legacy_value);

    let current = TranscriptRequest::classification(3);
    assert_eq!(current.filename(), "classification.md");
    let value = serde_json::to_value(current).unwrap();
    assert_eq!(
        value,
        json!({"classification": {"invocation": 3, "filename": "plan_markdown"}})
    );
    let parsed: TranscriptRequest = serde_json::from_value(value).unwrap();
    assert_eq!(parsed, current);
    assert_eq!(parsed.filename(), "classification.md");

    assert!(
        serde_json::from_value::<TranscriptRequest>(
            json!({"classification": {"invocation": 3, "filename": "../classification.md"}})
        )
        .is_err()
    );
}

#[test]
fn metadata_validation_allows_one_classification_per_filename_and_invocation() {
    let make_metadata = |transcripts: Vec<TranscriptRequest>| {
        let mut metadata =
            TaskMetadata::new("test", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.record_step_execution_start("plan", 1, OffsetDateTime::UNIX_EPOCH);
        metadata.step_executions[0].transcripts = transcripts
            .into_iter()
            .map(|request| AuxiliaryTranscript {
                request,
                status: TranscriptStatus::Completed,
            })
            .collect();
        metadata
    };
    let legacy = |invocation| TranscriptRequest::Classification {
        invocation,
        filename: ClassificationFilename::LegacyTranscript,
    };

    make_metadata(vec![legacy(1), TranscriptRequest::classification(2)])
        .validate_execution_identities()
        .unwrap();
    assert!(
        make_metadata(vec![legacy(1), TranscriptRequest::classification(1)])
            .validate_execution_identities()
            .is_err()
    );
    assert!(
        make_metadata(vec![legacy(1), legacy(2)])
            .validate_execution_identities()
            .is_err()
    );
}

#[test]
fn metadata_validation_allows_one_labeling_transcript_on_plan_only() {
    let make_metadata = |step_id: &str, transcripts: Vec<TranscriptRequest>| {
        let mut metadata =
            TaskMetadata::new("test", Utf8PathBuf::from("."), None, TaskKind::Workflow, 1);
        metadata.record_step_execution_start(step_id, 1, OffsetDateTime::UNIX_EPOCH);
        metadata.step_executions[0].transcripts = transcripts
            .into_iter()
            .map(|request| AuxiliaryTranscript {
                request,
                status: TranscriptStatus::Completed,
            })
            .collect();
        metadata
    };
    let labeling = TranscriptRequest::labeling(3);
    assert_eq!(labeling.filename(), "labeling.md");
    make_metadata("plan", vec![TranscriptRequest::classification(2), labeling])
        .validate_execution_identities()
        .unwrap();
    // Duplicate invocation with classification, zero invocation, duplicate
    // labeling filename, and non-plan step are all rejected.
    for invalid in [
        make_metadata(
            "plan",
            vec![
                TranscriptRequest::classification(2),
                TranscriptRequest::labeling(2),
            ],
        ),
        make_metadata("plan", vec![TranscriptRequest::labeling(0)]),
        make_metadata(
            "plan",
            vec![
                TranscriptRequest::labeling(2),
                TranscriptRequest::labeling(3),
            ],
        ),
        make_metadata("implement", vec![TranscriptRequest::labeling(1)]),
    ] {
        assert!(invalid.validate_execution_identities().is_err());
    }
}

#[test]
fn request_usage_cost_is_exclusive_and_sparse() {
    let mut record = crate::artifacts::RequestUsageRecord::default();
    assert_eq!(
        serde_json::to_value(&record).unwrap(),
        serde_json::json!({})
    );
    record.reported_turn_usd = Some(0.into());
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(
        serde_json::from_value::<crate::artifacts::RequestUsageRecord>(value).unwrap(),
        record
    );
    record.reported_turn_usd_partial = Some(1.into());
    assert!(serde_json::to_value(record).is_err());
    for invalid in [
        serde_json::json!({"reported_turn_usd":0,"reported_turn_usd_partial":1}),
        serde_json::json!({"unknown":1}),
    ] {
        assert!(serde_json::from_value::<crate::artifacts::RequestUsageRecord>(invalid).is_err());
    }
}

#[test]
fn request_usage_record_normalizes_exclusive_input_providers_only() {
    for provider in [
        "antigravity",
        " AGY ",
        "opencode",
        "opencode-go",
        "opencode-go/",
    ] {
        let record = crate::artifacts::RequestUsageRecord {
            provider: Some(provider.into()),
            input_tokens: 1_000,
            cached_input_tokens: 400,
            cache_write_input_tokens: Some(150),
            output_tokens: 50,
            ..Default::default()
        };
        let usage = record.usage();
        assert_eq!(usage.tokens_read, 1_550, "{provider}");
        assert_eq!(usage.tokens_cached, 400, "{provider}");
        assert_eq!(usage.tokens_cache_written, 150, "{provider}");
        assert_eq!(usage.tokens_written, 50, "{provider}");
    }
    for provider in ["openai", "claude", "copilot", "muse/meta"] {
        let record = crate::artifacts::RequestUsageRecord {
            provider: Some(provider.into()),
            input_tokens: 1_000,
            cached_input_tokens: 400,
            cache_write_input_tokens: Some(150),
            output_tokens: 50,
            ..Default::default()
        };
        let usage = record.usage();
        assert_eq!(usage.tokens_read, 1_000, "{provider}");
        assert_eq!(usage.tokens_cached, 400, "{provider}");
        assert_eq!(usage.tokens_cache_written, 150, "{provider}");
        assert_eq!(usage.tokens_written, 50, "{provider}");
    }
}

#[test]
fn tracker_plan_sync_round_trips_remains_backward_compatible_and_survives_runtime_writes() {
    let (_temp, root) = temp_utf8_dir();
    let mut metadata = TaskMetadata::new(
        "plan_implement_review",
        root.clone(),
        None,
        TaskKind::Workflow,
        1,
    );

    // Legacy task.json without tracker_plan_sync deserializes cleanly and omits field when None.
    let legacy_json = serde_json::to_value(&metadata).unwrap();
    assert!(legacy_json.get("tracker_plan_sync").is_none());
    let parsed_legacy: TaskMetadata = serde_json::from_value(legacy_json).unwrap();
    assert!(parsed_legacy.tracker_plan_sync.is_none());

    let sync_v1 = TaskTrackerPlanSync {
        connector_id: "linear".to_owned(),
        provider: crate::connectors::TrackerProvider::Linear,
        remote_id: "lin-1".to_owned(),
        remote_key: "ENG-1".to_owned(),
        synced_step_id: "plan".to_owned(),
        synced_sequence: 1,
        content_digest: "digest-v1".to_owned(),
        synced_title: Some("Plan Title".to_owned()),
        comment_id: Some("comment-1".to_owned()),
        comment_url: Some("https://linear.app/acme/issue/ENG-1#comment-1".to_owned()),
        synced_at: OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
    };
    metadata.tracker_plan_sync = Some(sync_v1.clone());
    let value = serde_json::to_value(&metadata).unwrap();
    assert_eq!(value["tracker_plan_sync"]["synced_step_id"], json!("plan"));
    assert_eq!(value["tracker_plan_sync"]["comment_id"], json!("comment-1"));
    let round_tripped: TaskMetadata = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(round_tripped.tracker_plan_sync, Some(sync_v1.clone()));

    // Unknown fields inside tracker_plan_sync are rejected (deny_unknown_fields).
    let mut bad = value;
    bad["tracker_plan_sync"]["unexpected"] = json!(true);
    assert!(serde_json::from_value::<TaskMetadata>(bad).is_err());

    // Concurrent runner metadata write must preserve tracker_plan_sync written on disk.
    let store = crate::artifacts::ArtifactStore::create(&root, &metadata).unwrap();
    let mut stale_runner_copy = store.read_metadata().unwrap();
    stale_runner_copy.tracker_plan_sync = None;
    stale_runner_copy.title = "Runner updated title".to_owned();
    store
        .write_runtime_metadata_preserving_user_fields(&mut stale_runner_copy)
        .unwrap();
    assert_eq!(stale_runner_copy.tracker_plan_sync, Some(sync_v1.clone()));
    assert_eq!(
        store.read_metadata().unwrap().tracker_plan_sync,
        Some(sync_v1.clone())
    );

    // Newer sequence on disk wins over older sequence in runner memory.
    let sync_v2 = TaskTrackerPlanSync {
        synced_step_id: "replan".to_owned(),
        synced_sequence: 2,
        content_digest: "digest-v2".to_owned(),
        synced_at: OffsetDateTime::from_unix_timestamp(1_700_000_100).unwrap(),
        ..sync_v1.clone()
    };
    store
        .mutate_current_metadata(|current| {
            current.tracker_plan_sync = Some(sync_v2.clone());
            Ok(true)
        })
        .unwrap();
    let mut older_runner_copy = store.read_metadata().unwrap();
    older_runner_copy.tracker_plan_sync = Some(sync_v1);
    store
        .write_runtime_metadata_preserving_user_fields(&mut older_runner_copy)
        .unwrap();
    assert_eq!(older_runner_copy.tracker_plan_sync, Some(sync_v2.clone()));
    assert_eq!(
        store.read_metadata().unwrap().tracker_plan_sync,
        Some(sync_v2.clone())
    );

    // Newer synced_at on disk also wins when falling back to an earlier plan sequence
    // (e.g. after skipping a failed retried replan).
    let sync_fallback = TaskTrackerPlanSync {
        synced_step_id: "plan".to_owned(),
        synced_sequence: 1,
        content_digest: "digest-fallback".to_owned(),
        synced_at: OffsetDateTime::from_unix_timestamp(1_700_000_200).unwrap(),
        ..sync_v2.clone()
    };
    store
        .mutate_current_metadata(|current| {
            current.tracker_plan_sync = Some(sync_fallback.clone());
            Ok(true)
        })
        .unwrap();
    let mut pre_fallback_runner_copy = store.read_metadata().unwrap();
    pre_fallback_runner_copy.tracker_plan_sync = Some(sync_v2);
    store
        .write_runtime_metadata_preserving_user_fields(&mut pre_fallback_runner_copy)
        .unwrap();
    assert_eq!(
        pre_fallback_runner_copy.tracker_plan_sync,
        Some(sync_fallback.clone())
    );
    assert_eq!(
        store.read_metadata().unwrap().tracker_plan_sync,
        Some(sync_fallback)
    );
}
