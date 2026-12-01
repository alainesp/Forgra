use camino::Utf8PathBuf;
use serde_json::json;
use tempfile::tempdir;

use crate::artifacts::ArtifactStore;
use crate::workflows::types::{GateResult, Step};

use super::*;

#[test]
fn task_transcript_format_defaults_legacy_but_new_metadata_persists_readable_v3() {
    let temp = tempdir().unwrap();
    let target = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let metadata = TaskMetadata::new("test", target.clone(), None, TaskKind::Workflow, 1);
    let mut value = serde_json::to_value(&metadata).unwrap();

    assert_eq!(metadata.transcript_format, TaskTranscriptFormat::ReadableV3);
    assert_eq!(value["transcript_format"], json!("readable_v3"));

    value.as_object_mut().unwrap().remove("transcript_format");
    let legacy: TaskMetadata = serde_json::from_value(value).unwrap();
    assert_eq!(legacy.transcript_format, TaskTranscriptFormat::LegacyV2);

    let store = ArtifactStore::create(&target, &metadata).unwrap();
    let mut changed = metadata.clone();
    changed.transcript_format = TaskTranscriptFormat::LegacyV2;
    assert!(store.replace_metadata(&changed).is_err());
    assert!(ArtifactStore::create(&target, &changed).is_err());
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
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
fn step_task_metadata_timestamps_deserialize_legacy_runs() {
    let parsed: StepTaskMetadata = serde_json::from_value(json!({
        "id": "plan",
        "harness": "fake_codex",
        "mode": "read_only",
        "status": "pending",
        "attempts": 0
    }))
    .unwrap();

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
fn step_retry_state_deserializes_legacy_and_serializes_used_counters() {
    let legacy: StepRetryState = serde_json::from_value(json!({
        "process_retries_used": 2
    }))
    .unwrap();
    assert_eq!(legacy.process_retries_used, 2);
    assert_eq!(legacy.structured_repair_retries_used, 0);
    assert_eq!(legacy.lifecycle_refresh_stale_head_retries_used, 0);
    assert_eq!(legacy.implement_preflight_stale_head_retries_used, 0);
    assert_eq!(legacy.git_patch_replay_stale_head_retries_used, 0);

    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
fn step_execution_record_rejects_missing_execution_directory() {
    let parsed = serde_json::from_value::<StepExecutionRecord>(json!({
        "sequence": 3,
        "step_id": "review",
        "attempt": 1,
        "started_at": OffsetDateTime::UNIX_EPOCH,
        "completed_at": OffsetDateTime::UNIX_EPOCH
    }));

    assert!(parsed.is_err());
}

#[test]
fn step_usage_metrics_serialize_sparsely() {
    let legacy_usage: StepUsageMetrics = serde_json::from_value(json!({
        "tool_calls": 1,
        "context_window_compactions": 2,
        "inferred_context_window_compactions": 99,
        "tokens_read": 100
    }))
    .unwrap();
    assert_eq!(legacy_usage.context_window_compactions, 2);
    assert_eq!(legacy_usage.tokens_read, 100);
    assert_eq!(legacy_usage.tokens_cache_written, 0);

    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
fn harness_invocation_usage_deserializes_legacy_and_serializes_sparsely() {
    let legacy: HarnessInvocationAudit = serde_json::from_value(json!({
        "step_id": "plan",
        "invocation_index": 1,
        "attempt": 1,
        "harness": "fake_codex",
        "strategy": "prompt",
        "mode": "read_only",
        "cwd": ".",
        "started_at": OffsetDateTime::UNIX_EPOCH,
        "status": "completed"
    }))
    .unwrap();
    assert!(legacy.usage.is_empty());
    assert!(legacy.request_usage.is_empty());

    let mut populated = legacy;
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
fn step_task_metadata_deserializes_legacy_auxiliary_artifacts_default() {
    let parsed: StepTaskMetadata = serde_json::from_value(json!({
        "id": "implement",
        "harness": "fake_codex",
        "mode": "mutating",
        "status": "completed",
        "attempts": 1,
        "artifact": "artifacts/implement.json"
    }))
    .unwrap();

    assert!(parsed.auxiliary_artifacts.is_empty());
    assert!(parsed.warnings.is_empty());
}

#[test]
fn step_task_metadata_skipped_freezes_only_started_steps() {
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
fn stale_step_task_metadata_legacy_key_is_ignored() {
    let parsed: StepTaskMetadata = serde_json::from_value(json!({
        "id": "plan",
        "harness": "fake_antigravity",
        "agent": "fake_opencode",
        "mode": "read_only",
        "status": "pending",
        "attempts": 0
    }))
    .unwrap();
    assert_eq!(parsed.harness, Some(HarnessKind::FakeAntigravity));

    let parsed: StepTaskMetadata = serde_json::from_value(json!({
        "id": "plan",
        "agent": "fake_claude",
        "mode": "read_only",
        "status": "pending",
        "attempts": 0
    }))
    .unwrap();
    assert_eq!(parsed.harness, None);
}

#[test]
fn step_task_metadata_records_harness_only_for_harness_steps() {
    let harness_step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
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
    let step = Step::harness::<GateResult>(
        "plan",
        crate::workflows::types::HarnessKind::FakeCodex,
        "test",
        Vec::new(),
        crate::workflows::types::StepMode::ReadOnly,
        std::time::Duration::from_secs(1),
        crate::workflows::types::PermissionPosture::ReadOnly,
    )
    .unwrap();
    let target = Utf8PathBuf::from("repo");
    let mut metadata = TaskMetadata::new("test", target, None, TaskKind::Workflow, 1);
    metadata.steps = vec![StepTaskMetadata::pending(&step)];
    let original_updated_at = metadata.updated_at;

    metadata
        .update_step("plan", |step| {
            step.mark_completed("artifacts/plan.json".to_owned());
        })
        .unwrap();

    assert!(metadata.updated_at >= original_updated_at);
    assert_eq!(
        metadata
            .step("plan")
            .and_then(|step| step.artifact.as_deref()),
        Some("artifacts/plan.json")
    );
    assert!(metadata.update_step("missing", |_| {}).is_err());
}

#[test]
fn task_metadata_serial_defaults_false_and_is_persisted() {
    let target = Utf8PathBuf::from("repo");
    let metadata = TaskMetadata::new("test", target, None, TaskKind::Workflow, 1);
    let mut value = serde_json::to_value(&metadata).unwrap();

    assert_eq!(value["serial"], json!(false));
    value.as_object_mut().unwrap().remove("serial");
    value.as_object_mut().unwrap().remove("labels");

    let parsed: TaskMetadata = serde_json::from_value(value).unwrap();
    assert!(!parsed.serial);
    assert!(parsed.labels.is_empty());
}

#[test]
fn task_metadata_subtasks_default_and_round_trip() {
    let parent_id = Uuid::new_v4();
    let child_id = Uuid::new_v4();
    let previous_sibling_id = Uuid::new_v4();
    let mut value = json!({
        "task_id": parent_id,
        "storage_layout": "execution_v1",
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
        TaskStatus::Running,
        TaskStatus::WaitingForDependencies,
        TaskStatus::WaitingForUser,
        TaskStatus::Blocked,
        TaskStatus::Stopped,
        TaskStatus::Failed,
        TaskStatus::CompletedPendingDelivery,
        TaskStatus::Completed,
        TaskStatus::Queued,
        TaskStatus::Completed,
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
